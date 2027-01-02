// Browser presentation adapter, not an identity matcher. The RPC continues
// using its existing visible-metadata literal search; matching a substring
// must never be treated as an exact DOI or automatic research association.
// Match the standalone DOI wrapper rules in litshop-core/src/identifier.rs.
// Preserve the original display query and bind all cursors to it in the host.
const trimUnicode=(s:string)=>s.replace(/^\p{White_Space}+|\p{White_Space}+$/gu,'');

export function metadataLookupQuery(query:string):string {
  let value=trimUnicode(query),wrapped=false;
  if(value.startsWith('<')&&value.endsWith('>')){
    value=trimUnicode(value.slice(1,-1));wrapped=true;
  }
  const tagged=/^(?:doi:|urn:doi:)/i.exec(value);
  if(tagged){value=trimUnicode(value.slice(tagged[0].length));wrapped=true;}
  const resolver=/^https?:\/\/(?:dx\.)?doi\.org\//i.exec(value);
  if(resolver){
    const path=value.slice(resolver[0].length).split(/[?#]/,1)[0]!;
    try{value=decodeURIComponent(path);}catch{return query;}
    wrapped=true;
  }
  // A plain metadata term, including a bare DOI, still follows the exact
  // existing RPC behavior. No general URL parsing, external fetch, or prose
  // extraction. A wrapped identifier must validate in its entirety.
  if(!wrapped)return query;
  const slash=value.indexOf('/');
  if(slash<0||!value.startsWith('10.'))return query;
  const registrant=value.slice(3,slash),suffix=value.slice(slash+1);
  if(registrant.length<4||registrant.length>32||!/^\d+(?:\.\d+)*$/.test(registrant)||!suffix||
     Buffer.byteLength(value,'utf8')>1024||/[\p{White_Space}\p{Cc}]/u.test(value))return query;
  return value.replace(/[A-Z]/g,c=>c.toLowerCase());
}
