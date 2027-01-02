// Optional browser acceptance, after build.mjs: node test/api-statistics.browser.mjs
// Ephemeral loopback fixture, never hosted by the product or mixed into RPC data.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdtemp, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {once} from 'node:events';
const dir=await mkdtemp(join(tmpdir(),'litshop-api-chart-'));
const moduleScript=`
import {anchorApiStatistics,createApiStatisticsPanel} from './api-statistics.js';
const at=Date.UTC(2026,11,31,8),m={observedModelCalls:2,rpm:4,inputTotal:10000,write:240,readCache:8000,writeCache:0,tokenBasis:'provider_turn'};
const turns=Array.from({length:4},(_,i)=>({index:i,startedMs:at+i*3600000-30000,endedMs:at+i*3600000,metrics:m}));
try{
const root=createApiStatisticsPanel({turns,hasMore:true,onClose(){unbind();root.close();root.remove()},summaryRows:[{label:'工具',value:'7'}]});
document.querySelector('#trigger').focus();document.querySelector('main').append(root);root.showModal();const pane=document.querySelector('main');const unbind=anchorApiStatistics(root,pane);await new Promise(r=>setTimeout(r,0));
const find=(s)=>{const n=root.querySelector(s);if(!n)throw Error('missing '+s);return n};
const check=(v,e)=>{if(!v)throw Error(e)};
check(root.contains(document.activeElement),'initial focus');
check(root.matches(':modal'),'native top layer');const bounds=root.getBoundingClientRect();
const isCentered=()=>{const a=pane.getBoundingClientRect(),b=root.getBoundingClientRect();return Math.abs(b.x+b.width/2-a.x-a.width/2)<=1&&Math.abs(b.y+b.height/2-a.y-a.height/2)<=1};
check(isCentered(),'center in offset conversation');check(Math.abs(bounds.x+bounds.width/2-innerWidth/2)>10,'not centered in viewport');
pane.style.width='52%';await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));check(isCentered(),'follows resized conversation');
document.querySelector('#trigger').focus();check(root.contains(document.activeElement),'background is inert');
check(getComputedStyle(root,'::backdrop').backgroundColor!=='rgba(0, 0, 0, 0)','backdrop');check(root.offsetHeight>180,'plot height');
const points=root.querySelectorAll('.aps-series[data-series=input] circle');check(points.length===4,'retained input points');
find('.aps-hit').dispatchEvent(new PointerEvent('pointerenter'));check(find('.aps-point').textContent.includes('10.00k'),'point detail');
find('.aps-key[data-series=input]').click();check(!root.querySelector('.aps-series[data-series=input]'),'legend hides only one series');
find('[aria-label="TPM / RPM"]').click();check(!!find('.aps-series[data-series=tpm] path'),'rate line');
find('[aria-label="柱状图"]').click();check(root.querySelectorAll('.aps-series[data-series=rpm] rect').length===4,'rate bars');
const g=find('select');g.value='day';g.dispatchEvent(new Event('change'));check(root.querySelectorAll('.aps-series[data-series=rpm] rect').length===1,'daily bucket');
check(find('.aps-partial').textContent.includes('部分历史'),'partial window');check(find('.aps-summary').textContent.includes('工具7'),'provided total');
root.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));check(!root.isConnected&&document.activeElement.id==='trigger','Escape returns focus');
const empty=createApiStatisticsPanel({turns:[],onClose(){empty.close();empty.remove()}});document.querySelector('main').append(empty);empty.showModal();
check(!!empty.querySelector('.aps-empty')&&!empty.querySelector('.aps-chart svg'),'empty has no demo points');empty.querySelector('[aria-label=关闭]').click();check(!empty.isConnected,'close');
document.body.dataset.result='passed';document.body.append('PASS: API rate history interactions');
}catch(e){document.body.dataset.result='failed';document.body.append(String(e));}
`;
const html='<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="/api-statistics.css"><button id="trigger">open</button><main style="position:relative;margin-left:27%;width:60%;height:80vh"></main><script type="module" src="/check.js"></script>';
const files=new Set(['/api-statistics.js','/api-statistics-projection.js','/contracts.js','/api-statistics.css']);
const server=createServer(async(req,res)=>{const p=req.url;
  if(p==='/'){res.writeHead(200,{'content-type':'text/html; charset=utf-8'}).end(html);return}
  if(p==='/check.js'){res.writeHead(200,{'content-type':'text/javascript'}).end(moduleScript);return}
  if(!files.has(p)){res.writeHead(404).end();return}
  try{const bytes=await readFile(new URL('../dist'+p,import.meta.url));res.writeHead(200,{'content-type':p.endsWith('css')?'text/css':'text/javascript'}).end(bytes)}catch{res.writeHead(500).end()}
});
try{
 server.listen(Number(process.env.TEST_PORT??0),'127.0.0.1');await once(server,'listening');
 if(process.argv.includes('--serve')){console.log('Open the isolated browser test at http://127.0.0.1:'+server.address().port);await once(process,'SIGTERM')}else{
 const browser=spawn(process.env.CHROMIUM??'/usr/bin/chromium',['--headless=new','--no-sandbox','--disable-dev-shm-usage','--disable-gpu','--disable-background-networking','--disable-extensions','--no-first-run','--user-data-dir='+dir,'--virtual-time-budget=3500','--dump-dom','http://127.0.0.1:'+server.address().port]);
 let out='';browser.stdout.on('data',b=>out+=b);browser.stderr.resume();const timer=setTimeout(()=>browser.kill('SIGKILL'),18000);try{const [code]=await once(browser,'close');assert.equal(code,0);assert.match(out,/data-result="passed"/,out)}finally{clearTimeout(timer)}
 console.log('Chromium: focus, width, hover values, legend, modes, hourly/daily buckets, partial history, Escape, close and no-data state passed');
 }
}finally{server.close();await rm(dir,{recursive:true,force:true})}
