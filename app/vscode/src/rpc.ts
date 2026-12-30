import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import path from 'node:path';
import { realpath, stat } from 'node:fs/promises';
import { create, fromBinary, toBinary, type MessageInitShape } from '@bufbuild/protobuf';
import {
  ApplicationRequestSchema, FrameSchema, HostResponseSchema, PreviewAvailability, DocumentKind,
  type ApplicationResponse, type Capabilities, type Frame, type ItemCursor, type ItemPage, type ItemDetail, type ResearchPage,
} from '../../../crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb';

export const MAX_FRAME = 512 * 1024;
const MAX_ID = BigInt(Number.MAX_SAFE_INTEGER);
const MAX_PENDING = 16;
type Method = NonNullable<MessageInitShape<typeof ApplicationRequestSchema>['method']>;
type Result = ApplicationResponse['result'];
type ResponseValues = { itemPage:ItemPage; itemDetail:ItemDetail; researchPage:ResearchPage };
export type HostProbe = { preview(kind: DocumentKind): PreviewAvailability };
export type Scope = { executable: string; library: string; researchBase?: string };
export { DocumentKind, PreviewAvailability };
export class RpcProblem extends Error {
  constructor(message: string, readonly code?: number) { super(message); }
}
function demand(ok: unknown, message: string): asserts ok {
  if (!ok) throw new RpcProblem(message);
}

function readVarint(buf: Uint8Array, cursor: { at: number }): bigint {
  let value = 0n;
  for (let i = 0; i < 10; ++i) {
    demand(cursor.at < buf.length, 'Truncated RPC varint');
    const byte = buf[cursor.at++];
    demand(i !== 9 || byte <= 1, 'Invalid RPC varint');
    value |= BigInt(byte & 127) << BigInt(7 * i);
    if (!(byte & 128)) return value;
  }
  throw new RpcProblem('Invalid RPC varint');
}
/** Reject protobuf singular-field merging at the security-critical envelope, as Rust does. */
export function verifyEnvelope(bytes: Uint8Array) {
  const c = { at: 0 }, direction = readVarint(bytes, c);
  demand(direction >= 10n && direction <= 42n && direction % 8n === 2n, 'Invalid RPC direction');
  const size = readVarint(bytes, c);
  demand(size === BigInt(bytes.length - c.at), 'Ambiguous RPC direction');
  let id = false, operation = false;
  while (c.at < bytes.length) {
    const key = readVarint(bytes, c), tag = key >> 3n, wire = key & 7n;
    if (tag === 1n) {
      demand(!id && wire === 0n, 'Duplicate or invalid RPC ID');
      const val = readVarint(bytes, c);
      demand(val > 0n && val <= MAX_ID, 'Invalid RPC ID');
      id = true;
    } else {
      demand(tag >= 2n && wire === 2n && !operation, 'Ambiguous RPC operation');
      const len = readVarint(bytes, c);
      demand(len <= BigInt(bytes.length - c.at), 'Truncated RPC operation');
      c.at += Number(len); operation = true;
    }
  }
  demand(id && operation, 'Incomplete RPC envelope');
}
export function encode(frame: MessageInitShape<typeof FrameSchema>): Buffer {
  const raw = toBinary(FrameSchema, create(FrameSchema, frame));
  demand(raw.length > 0 && raw.length <= MAX_FRAME, 'RPC frame exceeds limit');
  verifyEnvelope(raw);
  const data = Buffer.allocUnsafe(raw.length + 4);
  data.writeUInt32BE(raw.length, 0); data.set(raw, 4);
  return data;
}
/** Copies at most a single bounded frame, including partial/multiple chunks. */
export class FrameDecoder {
  private header = Buffer.alloc(4);
  private headerUsed = 0;
  private payload?: Buffer;
  private used = 0;
  constructor(private readonly onFrame: (frame: Frame) => void) {}
  feed(chunk: Buffer) {
    let offset = 0;
    while (offset < chunk.length) {
      if (!this.payload) {
        const take = Math.min(4 - this.headerUsed, chunk.length - offset);
        chunk.copy(this.header, this.headerUsed, offset, offset + take);
        this.headerUsed += take; offset += take;
        if (this.headerUsed < 4) continue;
        const n = this.header.readUInt32BE(0);
        demand(n > 0 && n <= MAX_FRAME, 'RPC frame exceeds limit');
        this.payload = Buffer.allocUnsafe(n); this.used = 0;
      }
      const take = Math.min(this.payload.length - this.used, chunk.length - offset);
      chunk.copy(this.payload, this.used, offset, offset + take);
      offset += take; this.used += take;
      if (this.used === this.payload.length) {
        const payload = this.payload;
        this.payload = undefined; this.headerUsed = 0; this.used = 0;
        verifyEnvelope(payload);
        const frame = fromBinary(FrameSchema, payload);
        demand(frame.direction.case !== undefined, 'Missing RPC direction');
        this.onFrame(frame);
      }
    }
  }
  finish() { demand(!this.payload && !this.headerUsed, 'Truncated RPC stream'); }
}
/** Canonicalize only owner-chosen paths; no discovery, PATH, extension settings or workspace config. */
export async function canonicalScope(scope: Scope): Promise<Scope> {
  const clean = async (p: string, kind: 'file' | 'directory') => {
    demand(path.isAbsolute(p) && !/[\u0000-\u001f\u007f]/.test(p), 'Choose an absolute local path');
    const actual = await realpath(p);
    const info = await stat(actual);
    demand(kind === 'file' ? info.isFile() : info.isDirectory(), 'Invalid selected path');
    return actual;
  };
  const executable = await clean(scope.executable, 'file');
  demand(path.basename(executable).toLowerCase() === (process.platform === 'win32' ? 'litshopd.exe' : 'litshopd'), 'Choose the native Litshop daemon executable');
  return { executable, library: await clean(scope.library,'directory'), researchBase: scope.researchBase ? await clean(scope.researchBase,'directory') : undefined };
}
export class ApplicationClient {
  private current?: { id: bigint; resolve: (v: Result) => void; reject: (e: Error) => void; timer: NodeJS.Timeout };
  private nextId = 1n;
  private lastHostId = 0n;
  private reverseCount = 0;
  private queue: Promise<unknown> = Promise.resolve();
  private queued = 0;
  private closed = false;
  private closing?: Promise<void>;
  private readonly exited: Promise<void>;
  private caps?: Capabilities;
  private constructor(private readonly child: ChildProcessWithoutNullStreams, private readonly host: HostProbe, private readonly timeout: number) {
    this.exited = new Promise(resolve => child.once('close', () => resolve()));
    const decoder = new FrameDecoder(frame => this.receive(frame));
    child.stdout.on('data', (data: Buffer) => {
      if (this.closed) return;
      try { decoder.feed(data); } catch { this.fail(new RpcProblem('Invalid application RPC frame')); }
    });
    child.stdout.once('end', () => {
      if (this.closed) return;
      try { decoder.finish(); } catch { this.fail(new RpcProblem('Truncated application RPC stream')); return; }
      this.fail(new RpcProblem('Application daemon disconnected'));
    });
    child.stderr.resume(); // Never display daemon stderr, paths or inherited secrets.
    child.on('error', () => this.fail(new RpcProblem('Could not start application daemon')));
    child.stdin.on('error', () => this.fail(new RpcProblem('Application RPC write failed')));
    child.once('close', () => this.fail(new RpcProblem('Application daemon exited')));
  }
  static async connect(approved: Scope, host: HostProbe, signal?: AbortSignal, timeout = 20000): Promise<ApplicationClient> {
    demand(timeout > 0 && timeout <= 120000, 'Invalid RPC deadline');
    demand(!signal?.aborted, 'Connection canceled');
    const scope = await canonicalScope(approved);
    demand(JSON.stringify(scope) === JSON.stringify(approved), 'Selected path changed; review and reconnect');
    demand(!signal?.aborted, 'Connection canceled');
    const env: NodeJS.ProcessEnv = {};
    for (const key of ['SystemRoot','WINDIR','TEMP','TMP','LANG','LC_ALL']) {
      const value = process.env[key]; if (value !== undefined) env[key] = value;
    }
    const argv = ['--library',scope.library];
    if (scope.researchBase) argv.push('--research-base',scope.researchBase);
    const child = spawn(scope.executable,argv,{cwd:path.dirname(scope.executable),env,stdio:['pipe','pipe','pipe'],shell:false,windowsHide:true});
    const client = new ApplicationClient(child,host,timeout);
    try {
      const r = await client.exchange({case:'initialize',value:{protocolVersion:1,clientName:'litshop-vscode',host:{previewCapability:true}}}, signal);
      demand(r.case === 'capabilities', 'Expected application capabilities');
      const c = r.value;
      demand(c.protocolVersion === 1 && c.libraryRead && !c.mutation && !c.eventSubscription && !c.workspaceBridge && !c.agentRuntimeBridge && c.maxFrameBytes === MAX_FRAME && c.maxPage === 64, 'Unsupported application daemon capabilities');
      client.caps = c;
      return client;
    } catch (error) { await client.dispose(); throw error; }
  }
  get capabilities() { demand(this.caps, 'RPC is not initialized'); return this.caps; }
  get isClosed() { return this.closed; }
  onClose(callback: () => void) { void this.exited.then(callback); }
  async list(after?: ItemCursor, signal?: AbortSignal) {
    const r = await this.request({case:'listLibrary',value:{limit:64,after}},signal);
    return this.expected(r,'itemPage');
  }
  async search(query: string, after?: ItemCursor, signal?: AbortSignal) {
    const r = await this.request({case:'searchLibrary',value:{query,limit:64,after}},signal);
    return this.expected(r,'itemPage');
  }
  async get(id:string, signal?:AbortSignal) {
    const r = await this.request({case:'getItem',value:{id}},signal); return this.expected(r,'itemDetail');
  }
  async studies(after?:string, signal?:AbortSignal) {
    demand(this.capabilities.researchRead,'No reviewed research root');
    const r = await this.request({case:'listResearch',value:{limit:64,after:after === undefined ? undefined : {value:after}}},signal);
    return this.expected(r,'researchPage');
  }
  private expected<C extends keyof ResponseValues>(r:Result,c:C): ResponseValues[C] {
    if (r.case !== c) {
      const e = new RpcProblem('Unexpected typed application response'); this.fail(e); throw e;
    }
    return r.value as ResponseValues[C];
  }
  private request(method:Method, signal?:AbortSignal): Promise<Result> {
    demand(this.caps && !this.closed && !signal?.aborted, 'Application RPC is closed or canceled');
    demand(this.queued < MAX_PENDING, 'Application RPC queue is full');
    ++this.queued;
    const result = this.queue.then(() => this.exchange(method,signal));
    this.queue = result.catch(() => undefined);
    return result.finally(() => --this.queued);
  }
  private async exchange(method:Method, signal?:AbortSignal): Promise<Result> {
    demand(!this.closed && !signal?.aborted && !this.current, 'Application RPC is closed, canceled or busy');
    const id = this.nextId++; demand(id <= MAX_ID,'Application request ID exhausted');
    const abort = () => this.fail(new RpcProblem('Application RPC canceled'));
    signal?.addEventListener('abort',abort,{once:true});
    try {
      const result = await new Promise<Result>((resolve,reject) => {
        const timer = setTimeout(() => this.fail(new RpcProblem('Application RPC deadline exceeded')),this.timeout);
        this.current = {id,resolve,reject,timer};
        this.reverseCount = 0;
        try { this.write({direction:{case:'applicationRequest',value:{requestId:id,method}}}); }
        catch { this.fail(new RpcProblem('Application RPC write failed')); }
        if (signal?.aborted) abort();
      });
      if (result.case === 'error') throw new RpcProblem('Application request rejected',result.value.code);
      return result;
    } finally { signal?.removeEventListener('abort',abort); }
  }
  private write(frame: MessageInitShape<typeof FrameSchema>) {
    demand(!this.closed && this.child.stdin.writable,'Application RPC write unavailable');
    this.child.stdin.write(encode(frame), error => { if (error) this.fail(new RpcProblem('Application RPC write failed')); });
  }
  private receive(frame:Frame) {
    demand(this.current && !this.closed,'Unexpected application RPC message');
    if (frame.direction.case === 'hostRequest') {
      const req = frame.direction.value;
      demand(++this.reverseCount <= 4,'Excess reverse Host requests');
      demand(req.requestId > this.lastHostId && req.requestId <= MAX_ID,'Invalid reverse Host RPC ID');
      this.lastHostId = req.requestId;
      let result: MessageInitShape<typeof HostResponseSchema>['result'];
      if (req.method.case === 'previewCapability') {
        let availability=PreviewAvailability.UNSUPPORTED;
        try { if (this.host.preview(req.method.value.kind) === PreviewAvailability.SUPPORTED) availability=PreviewAvailability.SUPPORTED; } catch {}
        result={case:'preview',value:{availability}};
      } else {
        result={case:'error',value:{code:-32601,message:'Host operation unsupported'}};
      }
      this.write({direction:{case:'hostResponse',value:{requestId:req.requestId,result}}});
      return;
    }
    demand(frame.direction.case === 'applicationResponse','Unsupported RPC direction');
    const reply=frame.direction.value;
    demand(reply.requestId===this.current.id && reply.result.case!==undefined,'Mismatched application response');
    const pending=this.current; this.current=undefined; clearTimeout(pending.timer); pending.resolve(reply.result);
  }
  private fail(error: Error) {
    if (this.current) {
      const p=this.current; this.current=undefined; clearTimeout(p.timer); p.reject(error);
    }
    void this.dispose();
  }
  dispose():Promise<void> {
    if (this.closing) return this.closing;
    this.closed = true;
    if (this.current) {
      const p=this.current; this.current=undefined; clearTimeout(p.timer); p.reject(new RpcProblem('Application RPC disconnected'));
    }
    this.child.stdin.end();
    if (this.child.exitCode === null && this.child.signalCode === null) this.child.kill();
    const timer=setTimeout(()=>{if(this.child.exitCode===null&&this.child.signalCode===null)this.child.kill('SIGKILL');},1500);
    this.closing=this.exited.finally(()=>clearTimeout(timer));
    return this.closing;
  }
}
