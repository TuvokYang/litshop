'use strict';
// Test the production isolated active-tab collector using self-authored DOM
// doubles. No live provider traffic, login, CAPTCHA, or downloaded content.
const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const source=fs.readFileSync(require('node:path').join(__dirname,'popup.js'),'utf8');
const start=source.indexOf('async function collectPage('),end=source.indexOf("byId('check').addEventListener",start);
async function collect(url,{meta={},ld={},title='Fixture',password=false,offline=true,pdf=false,contentType='text/html'}={}){
  const location=new URL(url),requests=[];
  const document={title,documentElement:{lang:'zh'},contentType,baseURI:url,
    querySelectorAll(s){
      if(s==='meta')return Object.entries(meta).flatMap(([name,values])=>[values].flat().map(content=>({content,getAttribute(k){return k==='name'?name:null;}})));
      if(s==='script[type="application/ld+json"]')return [{textContent:JSON.stringify(ld)}];
      throw Error('unexpected selector: '+s);
    },
    querySelector(s){if(s.includes('input[type="password"]'))return password?{}:null;if(s.includes('application/pdf'))return null;throw Error('unexpected selector: '+s);}
  };
  const ctx={document,location,URL,getSelection:()=>({toString:()=> 'Private selected text'}),TextEncoder,TextDecoder,AbortSignal,
    fetch(u){requests.push(String(u));throw Error('fixture denies all resources');}};
  const result=JSON.parse(JSON.stringify(await vm.runInNewContext(source.slice(start,end)+'\ncollectPage('+offline+',location.href,'+pdf+')',ctx)));
  assert.equal(requests.length,0);
  return result;
}
(async()=>{
  const citation={citation_title:'Synthetic paper',citation_author:'Fixture Author',citation_doi:'10.1234/fixture'};
  for(const url of ['https://www.cnki.net/','https://ieeexplore.ieee.org/','https://kns.cnki.net/kns8s/search','https://ieeexplore.ieee.org/search/searchresult.jsp']){
    assert.equal((await collect(url)).capture_error,'provider_article_required');
  }
  for(const url of ['https://login.cnki.net/sign-in','https://ieeexplore.ieee.org/captcha','https://sso.ieee.org/auth']){
    assert.equal((await collect(url,{meta:citation,pdf:true})).capture_error,'provider_article_required');
  }
  assert.equal((await collect('https://kns.cnki.net/detail/detail.aspx',{meta:citation,password:true,pdf:true})).capture_error,'provider_article_required');
  let a=await collect('https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=DEMO202601&sessionKey=secret&token=secret#auth',{meta:citation});
  assert.equal(a.metadata.DOI,'10.1234/fixture');
  assert.equal(a.url,'https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=DEMO202601');
  assert.equal(a.html,null);assert.equal(a.selection,null);assert.deepEqual(a.resources,[]);
  assert(a.warnings.includes('provider_metadata_only'));
  a=await collect('https://ieeexplore.ieee.org/document/1234?unknown=signed',{meta:citation});
  assert.equal(a.url,'https://ieeexplore.ieee.org/document/1234');
  assert.equal(a.html,null);assert.equal(a.selection,null);
  assert.equal((await collect('https://kns.cnki.net/detail/detail.aspx?filename=invalid%20id',{meta:citation})).url,'https://kns.cnki.net/detail/detail.aspx');
  assert.equal((await collect('https://ieeexplore.ieee.org/file.pdf',{contentType:'application/pdf',pdf:false})).capture_error,'provider_article_required');
  const url='https://ieeexplore.ieee.org/document/1234';
  a=await collect(url,{ld:{'@type':'ScholarlyArticle',url,headline:'Synthetic paper',doi:'10.1234/fixture',author:[{name:'Fixture Author'}]}});
  assert.equal(a.metadata.DOI,'10.1234/fixture');
  // Hostname boundary: this is not a real provider and must never be treated
  // as one merely because a textual URL starts with an official hostname.
  a=await collect('https://www.cnki.net.evil.invalid/page',{offline:false,meta:citation});
  assert.equal(a.selection,'Private selected text');assert(!a.warnings.includes('provider_metadata_only'));
  console.log('PASS manual provider capture gate: 14 synthetic controls; no provider requests, snapshots or credential fields collected');
})().catch(e=>{console.error(e);process.exitCode=1;});
