// npm ci --ignore-scripts && npm run generate
// The vendored compiler is resolved from the locked Rust workspace; no
// separately installed protoc is necessary. Generated TS is checked in.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";
const here=path.dirname(fileURLToPath(import.meta.url)), crate=path.resolve(here,"..");
function exec(file,args,cwd){
  const r=spawnSync(file,args,{cwd,encoding:"utf8",maxBuffer:32*1024*1024,shell:false});
  if(r.error||r.status!==0)throw Error(r.error?.message||r.stderr||file+" failed");
  return r.stdout;
}
const host=exec("rustc",["-vV"],crate).match(/^host:\s+(\S+)$/m)?.[1];
if(!host)throw Error("Rust host target unavailable");
const metadata=JSON.parse(exec("cargo",["metadata","--locked","--offline","--format-version","1","--filter-platform",host],crate));
const names={"linux:x64":"linux-x86_64","linux:arm64":"linux-aarch_64","linux:ia32":"linux-x86_32","linux:s390x":"linux-s390_64","linux:ppc64":"linux-ppcle_64","darwin:arm64":"macos-aarch_64","darwin:x64":"macos-x86_64","win32:x64":"win32","win32:arm64":"win32"};
const target=names[process.platform+":"+process.arch];if(!target)throw Error("No pinned protoc for this platform");
const pkg=metadata.packages.find(p=>p.name==="protoc-bin-vendored-"+target&&p.version==="3.2.0");if(!pkg)throw Error("Pinned protoc package unavailable; build Rust bindings first");
const protoc=path.join(path.dirname(pkg.manifest_path),"bin",process.platform==="win32"?"protoc.exe":"protoc");
const plugin=path.join(here,"node_modules",".bin",process.platform==="win32"?"protoc-gen-es.cmd":"protoc-gen-es");
exec(protoc,["-I","proto","--plugin=protoc-gen-es="+plugin,"--es_out=proto/generated/ts","--es_opt=target=ts","proto/litshop/application/v1/application.proto"],crate);
