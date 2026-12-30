'use strict';
// This is an independently written compatibility adapter, not Zotero code.
// VM is only an API boundary; untrusted execution requires native OS isolation.
const fs=require('node:fs'), path=require('node:path'), vm=require('node:vm');
const crypto=require('node:crypto');
const readline=require('node:readline');
const {stripTypeScriptTypes}=require('node:module');
const input=readline.createInterface({input:process.stdin,crlfDelay:Infinity});
const pending=new Map(), observers=new Map(), objects=new Map(), aliases=new Map(), collections=new Map(), canonicalCollections=new Map();
let sequence=0,nextObserver=0,context=null,pluginData=null,legacy=false,selected=[],selectedCollection=null,resources=new Map(),lifecycleKind='startup',translatorMode=false,privatePrefs=Object.create(null),prefDefaults=Object.create(null);
const tagNamesByID=new Map(),tagIDsByName=new Map();
const uiTabs=new Map(), readerListeners=new Map(); let uiSelected=null;
let packageRoot=null,packagePrefix=null,packageLoads=0,packageBytes=0,outputGrants=new Map();
const chromeAliases=new Map();
const prefObservers=new Map();let nextPrefObserver=0;
const send=v=>{const line=JSON.stringify(v);if(Buffer.byteLength(line)+1>1024*1024)throw Error('RPC message too large');process.stdout.write(line+'\n');};
const bridge=(method,params={})=>new Promise((resolve,reject)=>{if(pending.size>=64)return reject(Error('too many pending calls'));const id=++sequence;pending.set(id,{resolve,reject});send({jsonrpc:'2.0',id,method,params});});
// The Rust host embeds this exact pinned factual structural projection
// from the same include_str used by its independent validator.
const ZOTERO_SCHEMA=/*__LIT_ZOTERO_SCHEMA__*/null;
if(!ZOTERO_SCHEMA||ZOTERO_SCHEMA.version!==48||Object.keys(ZOTERO_SCHEMA.types).length!==40)throw Error('Invalid host structural schema');
const TYPE_NAMES=Object.freeze(Object.keys(ZOTERO_SCHEMA.types));
const FIELDS=new Set(['itemType','dateAdded','dateModified','arXiv','title']);
for(const t of Object.values(ZOTERO_SCHEMA.types))for(const [name,base] of t.fields){FIELDS.add(name);if(base)FIELDS.add(base);}
function adapterIds(names,namespace){
  const byId=new Map(),byName=new Map();
  for(const name of names){const id=numericAlias(namespace+':'+name);if(byId.has(id))throw Error('Synthetic type/field ID collision');byId.set(id,name);byName.set(name,id);}
  return {getName:id=>byId.get(Number(id))||false,getID:name=>byName.get(name)||false};
}
const typeIds=adapterIds(TYPE_NAMES,'item-type');
const fieldIds=adapterIds(FIELDS,'field');
function typeName(type){
  if(typeof type==='number')type=typeIds.getName(type);
  if(type==='software')type='computerProgram'; // explicit native legacy alias
  if(typeof type!=='string'||!Object.hasOwn(ZOTERO_SCHEMA.types,type))throw Error('Unsupported item type '+String(type));
  return type;
}
function fieldName(k){if(typeof k==='number')k=fieldIds.getName(k);if(typeof k!=='string'||!FIELDS.has(k))throw Error('Unsupported field '+String(k));return k;}
function typeSpec(kind){try{return ZOTERO_SCHEMA.types[typeName(kind)];}catch(_){return null;}}
function actualField(kind,requested){
  const t=typeSpec(kind);if(!t)return null;
  return t.fields.find(([name])=>name===requested)||t.fields.find(([,base])=>base===requested)||null;
}
const sharedBases=new Set(['title','date','publicationTitle','publisher','place','volume','pages','edition','language','shortTitle','journalAbbreviation','DOI','ISBN','ISSN','PMID','citationKey','url','abstractNote']);
function storageField(kind,requested){
  if(requested==='arXiv'&&typeSpec(kind)&&!['note','attachment','annotation'].includes(typeName(kind)))return 'arXiv'; // Lit extension, not official schema
  const field=actualField(kind,requested);return field?(field[1]&&sharedBases.has(field[1])?field[1]:field[0]):null;
}
function itemTypeFields(kind){return (typeSpec(kind)?.fields||[]).map(([name])=>name);}
function validCreator(kind,role){return !!typeSpec(kind)?.creators.some(([name])=>name===role);}
const ItemTypes=Object.freeze({getName:typeIds.getName,getID(name){try{return typeIds.getID(typeName(name));}catch(_){return false;}}});
const ItemFields=Object.freeze({
  ...fieldIds,
  isValidForType(field,type){try{const name=fieldName(field);return !!typeSpec(type)?.fields.some(([f])=>f===name);}catch(_){return false;}},
  getFieldIDFromTypeAndBase(type,base){try{const name=fieldName(base),f=typeSpec(type)?.fields.find(([,b])=>b===name);return f?fieldIds.getID(f[0]):false;}catch(_){return false;}},
  getBaseIDFromTypeAndField(type,field){try{const name=fieldName(field),f=typeSpec(type)?.fields.find(([n])=>n===name);return f?.[1]?fieldIds.getID(f[1]):false;}catch(_){return false;}},
  getItemTypeFields(type){return itemTypeFields(type).map(fieldIds.getID);}
});
function prefKey(name){if(typeof name!=='string'||!name.length||Buffer.byteLength(name)>256||/[\x00-\x1f\x7f]/.test(name))throw Error('Invalid plugin preference key');return name;}
function prefValue(value){if(typeof value==='boolean'||typeof value==='number'&&Number.isInteger(value)&&value>=-2147483648&&value<=2147483647||typeof value==='string'&&Buffer.byteLength(value)<=16384&&!value.includes('\0'))return value;throw Error('Only bounded scalar plugin preferences supported');}
function prefNotify(key){for(const o of prefObservers.values()){if(o.key===key){try{o.callback(Prefs.get(key));}catch(_){}}}}
const Prefs=Object.freeze({
  get(key,_global){key=prefKey(key);return Object.hasOwn(privatePrefs,key)?privatePrefs[key]:prefDefaults[key];},
  set(key,value,_global){key=prefKey(key);value=prefValue(value);const existed=Object.hasOwn(privatePrefs,key),old=privatePrefs[key];if(!existed&&Object.keys(privatePrefs).length>=256)throw Error('Plugin preference count exceeded');privatePrefs[key]=value;if(Buffer.byteLength(JSON.stringify(privatePrefs))>256*1024){if(existed)privatePrefs[key]=old;else delete privatePrefs[key];throw Error('Plugin preference bytes exceeded');}prefNotify(key);},
  clear(key,_global){key=prefKey(key);delete privatePrefs[key];prefNotify(key);},
  reset(key,global){return Prefs.clear(key,global);},
  registerObserver(key,callback,_global){key=prefKey(key);if(typeof callback!=='function')throw Error('Invalid observer');const id=++nextPrefObserver;prefObservers.set(id,{key,callback});return id;},
  unregisterObserver(id){prefObservers.delete(id);}
});

function checkLibrary(id){if(id!==undefined&&id!==null&&Number(id)!==1)throw Error('Only the currently open native user library is available');}
const idsOf=o=>[o.nativeID||o.id,o.numericId,o.key,o.legacyKey].filter(x=>x!==undefined&&x!==null);
function materialize(dto){
  if(!dto||typeof dto!=='object')throw Error('Invalid item payload');
  const key=dto.nativeID||dto.id;
  if(!key)throw Error('Missing native item identity');
  let obj=objects.get(key);
  if(!obj){obj=new Item(dto.itemType||'document',dto);objects.set(key,obj);}
  else if(obj._dirty.size===0&&!obj._saving){
    const full=Object.hasOwn(dto,'revision');
    if(full){
      if(!Number.isSafeInteger(dto.revision)||dto.revision<1)throw Error('Invalid native snapshot revision');
      if(obj._data.revision!==dto.revision||obj._data.attachmentVersion!==dto.attachmentVersion)delete obj._annotationCache;
      // Full native snapshots are authoritative, not patches. Removed
      // optional fields must disappear from a clean compatibility object.
      obj._data={...dto};
    }else if(Object.hasOwn(dto,'revisionHint')&&obj._data.revision!==undefined&&obj._data.revision!==dto.revisionHint){
      // Parent refresh indicates a newer child-note snapshot. Keep identity,
      // discard the now-unloaded old body; explicit getAsync obtains content.
      obj._data={...dto};
    }else obj._data={...obj._data,...dto};
  }
  for(const alias of idsOf(dto)){const k=String(alias);const old=aliases.get(k);if(old&&old!==obj)aliases.set(k,null);else if(!aliases.has(k)||old===obj)aliases.set(k,obj);}
  for(const child of [...(dto.notes||[]),...(dto.attachments||[])])materialize(child);
  for(const col of dto.collectionObjects||[])cacheCollection(col);
  for(const t of dto.tags||[])cacheTag(t.tag);
  return obj;
}
function cacheItem(obj){const dto=obj._data;const id=dto.nativeID||dto.id;objects.set(id,obj);for(const alias of idsOf(dto)){let k=String(alias);if(!aliases.has(k)||aliases.get(k)===obj)aliases.set(k,obj);else aliases.set(k,null);}for(const child of [...(dto.notes||[]),...(dto.attachments||[])])materialize(child);for(const t of dto.tags||[])cacheTag(t.tag);return obj;}
function cached(id){const key=String(id);if(aliases.has(key)&&aliases.get(key)===null)throw Error('Ambiguous compatibility alias');const obj=aliases.get(key)||objects.get(key);if(!obj)throw Error('Item not cached; use await Zotero.Items.getAsync(id)');return obj;}
const creatorValue=v=>{
  if(typeof v==='string')return {firstName:'',lastName:v,creatorType:'author',fieldMode:1};
  if(!v||typeof v!=='object')throw Error('Invalid creator object');
  const numeric=v.creatorTypeID===undefined?undefined:CreatorTypes.getName(v.creatorTypeID);
  if(v.creatorTypeID!==undefined&&!numeric)throw Error('Unsupported creator type ID');
  if(v.creatorType&&numeric&&v.creatorType!==numeric)throw Error('Creator type mismatch');
  return {firstName:String(v.firstName||''),lastName:String(v.name||v.lastName||''),creatorType:String(v.creatorType||numeric||'author'),fieldMode:v.name?1:Number(v.fieldMode||0)};
};
const tagValue=v=>typeof v==='string'?{tag:v,type:0}:{tag:String(v.tag||''),type:Number(v.type||0)};
const localCreatorTypes=['author','contributor','editor','translator','seriesEditor','interviewee','interviewer','director','scriptwriter','producer','castMember','sponsor','counsel','inventor','attorneyAgent','composer','performer','wordsBy','cartographer','programmer','artist','commenter','presenter','guest','podcaster','reviewedAuthor','recipient','bookAuthor','cosponsor'];
for(const t of Object.values(ZOTERO_SCHEMA.types))for(const [role] of t.creators)if(!localCreatorTypes.includes(role))localCreatorTypes.push(role);
const CreatorTypes=Object.freeze({
  getName(id){return localCreatorTypes[Number(id)-1]||false;},
  getID(name){const i=localCreatorTypes.indexOf(name);return i<0?false:i+1;},
  isValidForItemType(role,type){const name=typeof role==='number'?CreatorTypes.getName(role):role;return validCreator(type,name);},
  getTypesForItemType(type){return (typeSpec(type)?.creators||[]).map(([name,primary])=>({id:CreatorTypes.getID(name),name,creatorType:name,primary}));},
  getPrimaryIDForType(type){const p=typeSpec(type)?.creators.find(([,primary])=>primary);return p?CreatorTypes.getID(p[0]):false;}
});
const annotationCursors=new Map();
class Item {
  constructor(type='document',value=null){
    this._new=!value;this._data=value?{...value}:{itemType:typeName(type),title:'',creators:[],tags:[],collections:[],relations:{}};
    this._dirty=new Set();this._saving=false;
  }
  _assertEditable(){if(this._saving)throw Error('Native item operation in progress; await its completion');}
  _assertRegularEditable(){this._assertEditable();if(!this.isRegularItem())throw Error('Child metadata editing requires native typed API');}
  get id(){return legacy?this._data.numericId:this._data.nativeID||this._data.id;}
  get itemID(){return this._data.numericId;}
  get numericId(){return this._data.numericId;}
  get nativeID(){return this._data.nativeID||this._data.id;}
  get key(){return this._data.key;}
  get legacyKey(){return this._data.legacyKey;}
  get libraryID(){return 1;}
  get itemType(){return this._data.itemType;}
  get itemTypeID(){return ItemTypes.getID(this.itemType);}
  // A native local revision, never a Zotero server synchronization version.
  get version(){const r=this._data.revision??0;if(!Number.isSafeInteger(r)||r<0)throw Error("Native revision is outside JS integer bounds");return r;}
  getID(){return this.id;}
  getType(){return this.itemTypeID;}
  get parentItemID(){return this.parentID;}
  set parentItemID(id){this.parentID=id;}
  get parentItem(){return this.parentID?cached(this.parentID):undefined;}
  async getParentItemAsync(){
    if(this.isRegularItem())return undefined;
    if(this._new||!this.nativeID||objects.get(this.nativeID)!==this||this._dirty.size||this._saving)throw Error('Parent lookup requires a clean saved child');
    const id=this.nativeID,revision=this.version,parent=this._data.parentNativeID;
    if(revision<1||typeof parent!=='string'||!parent)throw Error('Load exact child with Items.getAsync before parent lookup');
    const dto=await bridge('items.parent',{id,expectedRevision:revision,expectedParent:parent});
    if(this.nativeID!==id||this.version!==revision||this._data.parentNativeID!==parent||this._dirty.size||this._saving)throw Error('Child changed during parent read');
    if(dto?.nativeID!==parent||dto?.revision!==revision||dto?.kind!==(this.isAnnotation()?'attachment':'item')||Buffer.byteLength(JSON.stringify(dto))>512*1024)throw Error('Invalid exact parent response');
    const existing=objects.get(parent);
    if(existing&&(existing._dirty.size||existing._saving))throw Error('Parent has pending local changes');
    return materialize(dto);
  }
  isTopLevelItem(){return cachedTopLevel(this)===this;}
  get topLevelItem(){return cachedTopLevel(this);}
  async getTopLevelItemAsync(){
    const request=topLevelRequest(this);
    const before=objects.get(request.expectedRoot);
    if(before&&(!canonicalUriItem(before)||!before.isRegularItem()||before.version!==request.expectedRevision))throw Error('Root cache has changed or pending edits');
    const dto=await bridge('items.topLevel',request);
    if(JSON.stringify(topLevelRequest(this))!==JSON.stringify(request))throw Error('Item changed during top-level lookup');
    const root=objects.get(request.expectedRoot),seed='item:'+request.expectedRoot;
    if(dto?.nativeID!==request.expectedRoot||dto.id!==request.expectedRoot||dto.kind!=='item'||dto.libraryID!==1||
      dto.revision!==request.expectedRevision||dto.key!==deterministicKey(seed)||dto.numericId!==numericAlias(seed)||
      Buffer.byteLength(JSON.stringify(dto))>512*1024||before!==root||
      root&&(!canonicalUriItem(root)||root.version!==request.expectedRevision||!root.isRegularItem())||
      [dto.nativeID,dto.key,String(dto.numericId)].some(k=>aliases.has(k)&&aliases.get(k)!==root))throw Error('Invalid or changed root snapshot');
    return materialize(dto);
  }
  get firstCreator(){return Items.getFirstCreatorFromData(this.itemTypeID,this.getCreatorsJSON());}
  setType(type){this.setField("itemType",typeName(type));}
  get parentID(){return legacy?this._data.parentNumericId:this._data.parentNativeID;}
  set parentID(id){this._assertEditable();if(!this._new||!this.isNote())throw Error('Parent setting supported only for a new note');this._data.parentInput=id;}
  get attachmentContentType(){return this._data.attachmentContentType||'';}
  get attachmentFilename(){return this.isAttachment()?this._data.attachmentFilename||'':'';}
  getFilename(){return this.attachmentFilename||false;}
  isFileAttachment(){return this.isAttachment()&&!!this.attachmentFilename;}
  isPDFAttachment(){return this.isFileAttachment()&&this.attachmentContentType.toLowerCase()==='application/pdf';}
  isNote(){return this.itemType==='note'||this._data.kind==='note';}
  isAttachment(){return this.itemType==='attachment'||this._data.kind==='attachment';}
  isAnnotation(){return this.itemType==='annotation'||this._data.kind==='annotation';}
  isRegularItem(){return !this.isNote()&&!this.isAttachment()&&!this.isAnnotation();}
  get annotationType(){return this._data.annotationType||'';}
  get annotationText(){if(this._data.annotationTruncated)throw Error('Annotation exceeds compatibility text budget');return this._data.annotationText||'';}
  get annotationComment(){if(this._data.annotationTruncated)throw Error('Annotation exceeds compatibility text budget');return this._data.annotationComment||'';}
  get annotationColor(){return this._data.annotationColor||'';}
  get annotationPageLabel(){return this._data.annotationPageLabel||'';}
  get annotationPosition(){return this._data.annotationPosition||'';}
  get annotationPositionPrecision(){return this._data.annotationPositionPrecision||'';}
  get annotationStale(){return !!this._data.annotationStale;}
  getAnnotations(){if(!this.isAttachment())throw Error('Annotation list requires attachment');if(!this._data.annotationCount)return[];if(!Array.isArray(this._annotationCache))throw Error('Annotations not loaded; await attachment.getAnnotationsAsync()');return this._annotationCache.map(cached);}
  async getAnnotationsPage(after=null,limit=100){
    if(!this.isAttachment()||this._new||!this.nativeID||objects.get(this.nativeID)!==this||this._dirty.size||this._saving)throw Error('Annotation list requires clean saved attachment');
    const id=this.nativeID,revision=this.version,version=this._data.attachmentVersion;
    if(revision<1||!Number.isSafeInteger(version)||version<1||!Number.isSafeInteger(limit)||limit<1||limit>100)throw Error('Invalid attachment revision or page limit');
    const token=after===null?null:annotationCursors.get(after);
    if(after!==null&&(!token||token.id!==id||token.revision!==revision||token.version!==version))throw Error('Unknown or stale annotation cursor');
    const page=await bridge('annotations.list',{id,version,expectedRevision:revision,after:token?.after??null,snapshot:token?.snapshot??null,limit});
    if(this.nativeID!==id||this.version!==revision||this._data.attachmentVersion!==version||this._dirty.size||this._saving)throw Error('Attachment changed during annotation read');
    if(page?.revision!==revision||typeof page.snapshot!=='string'||!/^[0-9a-f]{64}$/.test(page.snapshot)||token&&token.snapshot!==page.snapshot||!Array.isArray(page.items)||page.items.length>limit||Buffer.byteLength(JSON.stringify(page))>512*1024)throw Error('Invalid annotation response');
    let last=token?.after??'';
    for(const dto of page.items){
      if(dto.kind!=='annotation'||dto.parentNativeID!==id||dto.revision!==revision||dto.attachmentVersion!==version||typeof dto.nativeID!=='string'||dto.nativeID<=last)throw Error('Invalid annotation identity or order');
      const existing=objects.get(dto.nativeID);
      if(existing&&(existing._dirty.size||existing._saving||existing.version>revision))throw Error('Annotation has pending or newer snapshot');
      last=dto.nativeID;
    }
    let next=null;
    if(page.next!==null){
      if(page.items.length===0||page.next!==last||annotationCursors.size>=1000)throw Error('Invalid annotation continuation or cursor budget');
      next=Object.freeze({});annotationCursors.set(next,{id,revision,version,after:last,snapshot:page.snapshot});
    }
    return {items:page.items.map(materialize),next};
  }
  async getAnnotationsAsync(){
    let out=[],cursor=null;const revision=this.version,version=this._data.attachmentVersion;
    do{const p=await this.getAnnotationsPage(cursor,100);out.push(...p.items);if(out.length>1000)throw Error('Annotation list exceeds compatibility budget; use getAnnotationsPage');cursor=p.next;}while(cursor!==null);
    if(this.version!==revision||this._data.attachmentVersion!==version||out.length!==this._data.annotationCount)throw Error('Attachment annotation count changed; reload attachment');
    this._annotationCache=out.map(a=>a.nativeID);return out;
  }
  numAnnotations(){if(!this.isAttachment())throw Error('Annotation count requires attachment');return this._data.annotationCount??0;}
  hasAnnotations(){return this.numAnnotations()>0;}
  async numAnnotationsAsync(){
    if(!this.isAttachment()||this._new||!this.nativeID||objects.get(this.nativeID)!==this||this._dirty.size||this._saving)throw Error('Annotation count requires clean saved attachment');
    const id=this.nativeID,revision=this.version,version=this._data.attachmentVersion;
    if(revision<1||!Number.isSafeInteger(version)||version<1)throw Error('Load exact attachment before count');
    const result=await bridge('annotations.count',{id,version,expectedRevision:revision});
    if(this.nativeID!==id||this.version!==revision||this._data.attachmentVersion!==version||this._dirty.size||this._saving||result?.revision!==revision||!Number.isSafeInteger(result.count)||result.count<0||result.count!==this._data.annotationCount)throw Error('Invalid or changed annotation count');
    return result.count;
  }
  getNoteTitle(){if(!this.isNote())throw Error('Not a note');return this.getNote().split(/\r?\n/).map(s=>s.trim()).find(Boolean)?.replace(/^#+\s*/,'').slice(0,256)||'';}
  async getNoteDocumentAsync(){if(!this.isNote()||!this.nativeID)throw Error('Saved note required');return bridge('notes.document',{id:this.nativeID});}
  getNoteResourceDescriptors(){if(!this.isNote())throw Error('Not a note');return (this._data.noteResources||[]).map(r=>({...r}));}

  getField(k,_unformatted=false,_includeBaseMapped=false){
    if(k==='id'||k==='itemID')return this.id??'';
    if(k==='version')return this.version;
    if(k==='firstCreator')return this.firstCreator;
    if(k==='year')return String(this._data.date||'').match(/^\d{4}/)?.[0]||'';
    if(k==='title'&&this.isNote())return this.getNoteTitle();
    k=fieldName(k);
    if(['itemType','dateAdded','dateModified','title'].includes(k))return this._data[k]??'';
    if(!this.isRegularItem())return this._data[k]??'';
    const storage=storageField(this.itemType,k);
    return storage?(this._data[storage]??''):'';
  }
  getExtraField(fieldName){
    if(typeof fieldName!=='string'||!fieldName.trim()||fieldName.length>128)throw Error('Invalid extra field label');
    const label=fieldName.trim().toLowerCase();
    const raw=String(this.getField('extra')||'');
    if(Buffer.byteLength(raw)>256*1024)throw Error('Extra field exceeds compatibility budget');
    for(const line of raw.split(/\r?\n/)){
      const i=line.indexOf(':');
      if(i>0&&line.slice(0,i).trim().toLowerCase()===label)return line.slice(i+1).trim();
    }
    if((label==='citation key'||label==='citationkey')&&(this._data.citationKeyExplicit||this._dirty.has('citationKey')))return this.getField('citationKey');
    return '';
  }
  getUsedFields(asNames=false){
    if(!this.isRegularItem())throw Error('Used bibliographic fields require a regular item');
    const fields=itemTypeFields(this.itemType).filter(k=>{const v=this.getField(k);return v!==undefined&&v!==null&&v!=='';});
    fields.sort((a,b)=>ItemFields.getID(a)-ItemFields.getID(b));
    return asNames?fields:fields.map(k=>ItemFields.getID(k));
  }
  setField(k,v){
    this._assertRegularEditable();k=fieldName(k);
    if(k==='dateAdded'||k==='dateModified')throw Error('Native revision times are read-only');
    if(k==='itemType'){
      const kind=typeName(v);if(['note','attachment','annotation'].includes(kind))throw Error('Bibliographic item type required');
      this._data.itemType=kind;this._dirty.add('itemType');return;
    }
    const storage=storageField(this.itemType,k);
    if(!storage)throw Error('Field not valid for item type '+String(k));
    if(storage==='url'&&this._data.urlRedacted)throw Error('Hidden native URL requires explicit native editing');
    this._data[storage]=v===null?null:String(v);this._dirty.add(storage);
  }
  getCreators(){return (this._data.creators||[]).map(v=>{const c=creatorValue(v);return {...c,creatorTypeID:CreatorTypes.getID(c.creatorType)};});}
  getCreatorsJSON(){return (this._data.creators||[]).map(creatorValue);}
  getCreator(i){return this.getCreators()[i]||false;}
  getCreatorJSON(i){return this.getCreatorsJSON()[i]||false;}
  numCreators(){return this.getCreators().length;}
  setCreators(values){this._assertRegularEditable();if(!Array.isArray(values))throw Error('Creators must be array');const next=values.map(creatorValue);if(next.some(c=>!validCreator(this.itemType,c.creatorType)))throw Error('Creator role not valid for item type');this._data.creators=next;this._dirty.add('creators');}
  setCreator(i,c){const all=this.getCreatorsJSON();if(!Number.isInteger(i)||i<0||i>all.length)throw Error('Creator index out of range');all[i]=creatorValue(c);this.setCreators(all);}
  removeCreator(i){const all=this.getCreatorsJSON();all.splice(i,1);this.setCreators(all);}
  getTags(){return (this._data.tags||[]).map(tagValue);}
  setTags(values){this._assertRegularEditable();if(!Array.isArray(values))throw Error('Tags must be array');this._data.tags=values.map(tagValue);this._dirty.add('tags');}
  addTag(tag,type=0){const list=this.getTags();if(!list.some(x=>x.tag===tag))list.push({tag:String(tag),type:Number(type)});this.setTags(list);}
  removeTag(tag){this.setTags(this.getTags().filter(x=>x.tag!==tag));}
  hasTag(tag){return this.getTags().some(x=>x.tag===tag);}
  getCollections(){return legacy?(this._data.collectionObjects||[]).map(v=>v.numericId):[...(this._data.collections||[])];}
  inCollection(id,...unsupported){if(unsupported.length)throw Error('Unsupported collection membership flags');return directMembership(this,exactMembershipCollection(id)).member;}
  async inCollectionAsync(id,...unsupported){if(unsupported.length)throw Error('Unsupported collection membership flags');return readDirectMembership(this,exactMembershipCollection(id));}
  setCollections(values){this._assertRegularEditable();if(!Array.isArray(values))throw Error('Collections must be array');this._data.collections=[...values];this._data.collectionObjects=values.map(v=>lookupCollection(v)?._data).filter(Boolean);this._dirty.add('collections');}
  addToCollection(id){const all=this.getCollections();if(!all.includes(id))all.push(id);this.setCollections(all);}
  removeFromCollection(id){this.setCollections(this.getCollections().filter(x=>x!==id));}
  getRelations(){return JSON.parse(JSON.stringify(this._data.relations||{}));}
  setRelations(relations){this._assertRegularEditable();this._data.relations=JSON.parse(JSON.stringify(relations));this._dirty.add('relations');}
  get relatedItems(){const rel=this.getRelations()['dc:relation']||[];return rel.map(uri=>{const native=uri.startsWith('lit://items/')?uri.slice(12):null;if(!native)return uri;const target=objects.get(native);return target?.key||deterministicKey('item:'+native);});}
  addRelatedItem(item){const x=typeof item==='object'?item:cached(item);if(!x.isRegularItem()||!x.nativeID||x.nativeID===this.nativeID)throw Error('Invalid related item');const rel=this.getRelations(), uri='lit://items/'+x.nativeID;rel['dc:relation']=rel['dc:relation']||[];if(!rel['dc:relation'].includes(uri))rel['dc:relation'].push(uri);this.setRelations(rel);}
  removeRelatedItem(item){const x=typeof item==='object'?item:cached(item),uri='lit://items/'+x.nativeID;const rel=this.getRelations();rel['dc:relation']=(rel['dc:relation']||[]).filter(v=>v!==uri);this.setRelations(rel);}
  getNotes(){return (this._data.notes||[]).map(v=>legacy?v.numericId:v.nativeID||v.id);}
  getAttachments(){return (this._data.attachments||[]).map(v=>legacy?v.numericId:v.nativeID||v.id);}
  numNotes(...flags){if(flags.length>2||flags.some(f=>f!==false))throw Error('Trashed/embedded child counts unsupported');return this.getNotes().length;}
  numAttachments(...flags){if(flags.length>1||flags.some(f=>f!==false))throw Error('Trashed child counts unsupported');return this.getAttachments().length;}
  hasNotes(...flags){return this.numNotes(...flags)>0;}
  hasAttachments(...flags){return this.numAttachments(...flags)>0;}
  // Async compatibility extension: fresh exact native parent revision, IDs
  // only. Explicit full reload is required after an external native edit.
  async _directChildren(kind){
    if(!this.isRegularItem()||this._new||!this.nativeID||objects.get(this.nativeID)!==this||this._dirty.size||this._saving)throw Error('Direct children require a clean saved bibliographic item');
    const unit=this.nativeID,revision=this.version;
    if(revision<1)throw Error('Direct children require a loaded parent revision');
    const result=await bridge('items.children',{id:unit,expectedRevision:revision,kind});
    if(this.nativeID!==unit||this.version!==revision||this._dirty.size||this._saving)throw Error('Parent changed during child read');
    const rows=result?.items;
    if(result?.revision!==revision||!Array.isArray(rows)||rows.length>1000||rows.some(a=>a?.kind!==kind||typeof a.nativeID!=='string'||!Number.isSafeInteger(a.numericId))||new Set(rows.map(a=>a.nativeID)).size!==rows.length||Buffer.byteLength(JSON.stringify(rows))>512*1024)throw Error('Invalid bounded child response');
    const ids=rows.map(a=>legacy?a.numericId:a.nativeID),cachedIDs=kind==='note'?this.getNotes():this.getAttachments();
    if(ids.length!==cachedIDs.length||ids.some((id,i)=>id!==cachedIDs[i]))throw Error('Parent child identity changed; explicit reload required');
    return ids;
  }
  async getNotesAsync(...flags){if(flags.length)throw Error('Direct child options unsupported');return this._directChildren('note');}
  async getAttachmentsAsync(...flags){if(flags.length)throw Error('Direct child options unsupported');return this._directChildren('attachment');}
  async getBestAttachments(){
    if(!this.isRegularItem()||this._new||!this.nativeID||objects.get(this.nativeID)!==this||this._dirty.size||this._saving)throw Error('Best attachments require a clean saved bibliographic item');
    const unit=this.nativeID, revision=this.version;
    if(revision<1)throw Error('Best attachments require a loaded parent revision');
    const result=await bridge('attachments.best',{id:unit,expectedRevision:revision});
    if(this.nativeID!==unit||this.version!==revision||this._dirty.size||this._saving)throw Error('Parent changed during best attachment read');
    const rows=result?.items;
    if(result?.revision!==revision||!Array.isArray(rows)||rows.length>1000||
       rows.some(a=>a?.kind!=='attachment'||a.parentNativeID!==unit||a.revision!==revision||typeof a.nativeID!=='string'||!Number.isSafeInteger(a.attachmentVersion)||a.attachmentVersion<1)||
       new Set(rows.map(a=>a.nativeID)).size!==rows.length||
       Buffer.byteLength(JSON.stringify(rows))>512*1024)throw Error('Invalid bounded best attachment response');
    return rows.map(materialize);
  }
  async getBestAttachment(){return (await this.getBestAttachments())[0]||false;}
  getNote(){if(!this.isNote())throw Error('Not a note');if(this._data.noteTruncated)throw Error('Note exceeds compatibility read budget');if(typeof this._data.note!=='string')throw Error('Note not loaded; await Items.getAsync(id)');return this._data.note;}
  setNote(value){this._assertEditable();if(!this.isNote())throw Error('Not a note');this._data.note=String(value);this._dirty.add('note');}
  getFilePath(){if(!this.isAttachment())return false;const grant=[...resources.values()].find(r=>r.attachment&&r.attachment[0]===this._data.parentNativeID&&r.attachment[1]===this.nativeID&&r.attachmentVersion===this._data.attachmentVersion);return grant?.uri||false;}
  async getFilePathAsync(){const uri=this.getFilePath();return uri&&await bridge('resources.available',{uri})?uri:false;}
  async fileExists(){return !!(await this.getFilePathAsync());}
  get attachmentText(){const uri=this.getFilePath();if(!uri)return Promise.reject(Error('Attachment text requires explicitly granted resource'));return FileAPI.getContentsAsync(uri);}
  async saveTx(options){
    this._assertEditable();
    const queue=saveQueue(options);
    if(this.isAttachment()||this.isAnnotation())throw Error('Attachment/annotation writes require native typed editing, not compatibility API');
    if(!this._new&&this._dirty.size===0)return this.id;
    let result;let parentRevision=null;let createdNote=false;
    const queued=reserveEvent(queue);
    this._saving=true;
    try{
      if(this.isNote()){
        if(this._new&&!this._data.parentInput)throw Error('Creating child notes requires parentID');
        createdNote=this._new;
        let args;
        if(createdNote){
          // Native parent identity/revision must be fetched under the same
          // read scope. No append against a guessed/deleted/stale parent.
          const parent=await Items.getAsync(this._data.parentInput);
          if(!parent.isRegularItem()||parent._dirty.size||parent._saving)throw Error('Save the parent item before creating a child note');
          parentRevision=parent.version;
          args={id:parent.nativeID,revision:parentRevision,text:this._data.note||''};
        }else{
          parentRevision=this.version;
          args={id:this.nativeID,revision:parentRevision,text:this._data.note||''};
        }
        result=await bridge(createdNote?'notes.create':'notes.update',args);
      }else{
        const metadata={};
        for(const key of this._new?new Set(['itemType',...this._dirty]):this._dirty){if(key!=='title')metadata[key]=this._data[key];}
        const args=this._new?{title:this._data.title,metadata}:{id:this.nativeID,revision:this._data.revision,metadata,...(this._dirty.has('title')?{title:this._data.title}:{})};
        result=await bridge(this._new?'items.create':'items.updateMetadata',args);
      }
      if(queued)queued.complete(result.event);
      // Receipt is authoritative. Lock excludes overlapping saves, reloads
      // and setters while native work is pending; failed writes preserve draft.
      this._data=result.item;this._new=false;this._dirty.clear();cacheItem(this);
      if(this.isNote())reconcileParentNoteCache(this,parentRevision,createdNote);
    }finally{this._saving=false;queued?.cancel();}
    // Notifier callbacks run after the commit receipt and may perform another
    // explicit mutation. They never race the unacknowledged draft.
    if(!queued)await notify(result.event);return this.id;
  }
  async save(options){return this.saveTx(options);}
  async reload(dataTypes=null,reloadUnchanged=false){if(!this.nativeID)throw Error("Saved item required");return Items.reload(this.id,dataTypes,reloadUnchanged);}
  async addNote(text,options){
    this._assertRegularEditable();
    const queue=saveQueue(options);
    if(this._new||this._dirty.size)throw Error('Save clean parent first');
    let result;const priorRevision=this.version;const queued=reserveEvent(queue);this._saving=true;
    try{
      result=await bridge('items.addNote',{id:this.nativeID,revision:priorRevision,text:String(text)});
      if(queued)queued.complete(result.event);
    }finally{this._saving=false;queued?.cancel();}
    const note=materialize(result.note);
    reconcileParentNoteCache(note,priorRevision,true);
    if(!queued)await notify(result.event);
  }
  toNativeJSON(){return boundedApiClone({...this._data,id:this.id});}
  toAPIJSON(options={}){return itemApiJSON(this,options);}
  toJSON(options={}){return legacy?itemApiJSON(this,typeof options==='string'?{}:options):this.toNativeJSON();}
  fromJSON(json,options={}){this._assertEditable();applyItemAPIJSON(this,json,options);}

}
// Detached bounded JSON data only. This is not a storage or identity import;
// all persistence still goes through the native permission/revision bridge.
// A note write increments its native parent's revision. Reconcile only a
// clean canonical parent with the exact pre-write revision; never rebase a
// dirty or concurrently saving parent. This is a local cache update after
// a durable acknowledgement, not an additional fallible native write.
function reconcileParentNoteCache(note,priorRevision,created){
  const parent=objects.get(note._data.parentNativeID);
  if(!parent||parent._saving||parent._dirty.size||parent.version!==priorRevision)return;
  const revision=note.version;
  const prior=Array.isArray(parent._data.notes)?parent._data.notes:[];
  if(!created&&!prior.some(n=>(n.nativeID||n.id)===note.nativeID))return;
  if(created&&prior.some(n=>(n.nativeID||n.id)===note.nativeID))return;
  const descriptor={id:note.nativeID,nativeID:note.nativeID,numericId:note.numericId,key:note.key,libraryID:1,kind:'note',revisionHint:revision,parentNativeID:note._data.parentNativeID,parentNumericId:note._data.parentNumericId};
  const notes=prior.map(n=>(n.nativeID||n.id)===note.nativeID?descriptor:{...n,revisionHint:revision});
  if(created)notes.push(descriptor);
  parent._data={...parent._data,revision,notes,attachments:(parent._data.attachments||[]).map(a=>({...a,revision}))};
  cacheItem(parent);
}

function boundedApiClone(value){
  let nodes=0;
  function copy(v,depth){
    if(++nodes>20000||depth>16)throw Error('API JSON structure exceeds compatibility budget');
    if(v===null||typeof v==='boolean'||typeof v==='string')return v;
    if(typeof v==='number'&&Number.isFinite(v))return v;
    if(Array.isArray(v)){
      if(v.length>1000)throw Error('API JSON array exceeds compatibility budget');
      const out=[];for(let i=0;i<v.length;i++){const d=Object.getOwnPropertyDescriptor(v,String(i));if(!d||!Object.hasOwn(d,'value'))throw Error('Expected plain API JSON array');out.push(copy(d.value,depth+1));}return out;
    }
    if(v&&typeof v==='object'){
      const proto=Object.getPrototypeOf(v);
      if(Object.prototype.toString.call(v)!=='[object Object]'||(proto!==null&&Object.getPrototypeOf(proto)!==null)||Reflect.ownKeys(v).some(k=>typeof k!=='string'))throw Error('Expected plain API JSON object');
      const keys=Object.keys(v);
      if(keys.length>256)throw Error('API JSON object exceeds compatibility budget');
      const out=Object.create(null);
      for(const key of keys){
        if(key.length>128||['__proto__','constructor','prototype'].includes(key))throw Error('Unsafe API JSON key');
        const d=Object.getOwnPropertyDescriptor(v,key);
        if(!d||!Object.hasOwn(d,'value'))throw Error('Expected plain API JSON object');
        // Native DTOs can contain optional undefined fields; omit them like
        // normal JSON serialization, but never preserve mutable aliases.
        if(d.value!==undefined)out[key]=copy(d.value,depth+1);
      }
      return out;
    }
    throw Error('Unsupported API JSON value');
  }
  const cloned=copy(value,0),wire=JSON.stringify(cloned);
  if(Buffer.byteLength(wire)>512*1024)throw Error('API JSON byte budget exceeded');
  return JSON.parse(wire);
}
const apiScalarFields=[...FIELDS].filter(k=>!['itemType','dateAdded','dateModified'].includes(k));
const apiRelations=new Set(['dc:relation','owl:sameAs','dc:replaces','dcterms:isPartOf']);
function apiScalar(value,key){
  if(value===null||value===false){if(key==='title')throw Error('API title must be a string');return null;}
  if(typeof value!=='string'||value.includes('\0'))throw Error('Invalid API field '+key);
  const max={title:8192,DOI:4096,date:256,publicationTitle:4096,url:8192,abstractNote:256*1024,extra:64*1024,citationKey:128}[key]||8192;
  if(Buffer.byteLength(value)>max)throw Error('API field exceeds budget: '+key);
  if(key==='citationKey'&&value&&!/^[A-Za-z0-9_.:-]+$/.test(value))throw Error('Invalid citation key');
  return value;
}
function apiCreator(value){
  if(!value||typeof value!=='object'||Array.isArray(value)||Object.keys(value).some(k=>!['creatorType','firstName','lastName','name','fieldMode'].includes(k)))throw Error('Invalid API creator');
  const role=value.creatorType??'author';
  if(typeof role!=='string'||!CreatorTypes.getID(role))throw Error('Unsupported API creator type');
  const isLiteral=Object.hasOwn(value,'name')||value.fieldMode===1;
  if(value.fieldMode!==undefined&&value.fieldMode!==0&&value.fieldMode!==1)throw Error('Invalid creator field mode');
  if(Object.hasOwn(value,'name')&&(Object.hasOwn(value,'firstName')||Object.hasOwn(value,'lastName')||value.fieldMode===0)||value.fieldMode===1&&value.firstName)throw Error('Ambiguous literal creator');
  const first=isLiteral?'':(value.firstName??'');
  const last=isLiteral?(value.name??value.lastName??''):(value.lastName??'');
  if(typeof first!=='string'||typeof last!=='string'||!first.trim()&&!last.trim()||Buffer.byteLength(first)+Buffer.byteLength(last)>4096||/\x00/.test(first+last))throw Error('Invalid creator name');
  return {firstName:first,lastName:last,creatorType:role,fieldMode:isLiteral?1:0};
}
function apiTag(value){
  const t=typeof value==='string'?{tag:value}:value;
  if(!t||typeof t!=='object'||Array.isArray(t)||Object.keys(t).some(k=>!['tag','type'].includes(k))||
     typeof t.tag!=='string'||!t.tag||Buffer.byteLength(t.tag)>4096||t.tag.includes('\0')||
     ![0,1].includes(t.type??0))throw Error('Invalid API tag');
  return {tag:t.tag,type:t.type??0};
}
function apiParentKey(item){
  const native=item._data.parentNativeID;
  if(native){
    const parent=objects.get(native);
    if(parent?.key)return parent.key;
    if(item.isAnnotation()){if(!item._data.unitNativeID)throw Error('Annotation parent identity not loaded');return deterministicKey('attachment:'+item._data.unitNativeID+':'+native);}
    return deterministicKey('item:'+native);
  }
  if(item._data.parentInput)return cached(item._data.parentInput).key;
  return undefined;
}
function itemApiJSON(item,options={}){
  if(!options||typeof options!=='object'||Array.isArray(options)||Object.keys(options).some(k=>!['mode','skipStorageProperties'].includes(k)))throw Error('Unsupported API JSON export options');
  if(!item._new&&(!Number.isSafeInteger(item._data.revision)||item._data.revision<1))throw Error('API item snapshot not loaded; await Items.getAsync');
  const mode=options.mode??'new';
  if(!['new','full'].includes(mode)||options.skipStorageProperties!==undefined&&typeof options.skipStorageProperties!=='boolean')throw Error('Unsupported API JSON export mode');
  const out={itemType:item.itemType,version:item.version};
  if(item.key)out.key=item.key;
  if(item.isRegularItem()){
    for(const k of itemTypeFields(item.itemType)){
      const storage=storageField(item.itemType,k);
      if(k==='citationKey'&&!item._data.citationKeyExplicit&&!item._dirty.has(k))continue;
      if(k==='url'&&item._data.urlRedacted)continue;
      const v=item.getField(k);
      if(v!==''&&v!==null&&v!==undefined||mode==='full'&&Object.hasOwn(item._data,storage)||storage==='title')out[k]=String(v??'');
    }
    const creators=item.getCreatorsJSON();
    if(creators.some(c=>!validCreator(item.itemType,c.creatorType)))throw Error('Existing creator role is incompatible; review native metadata explicitly');
    out.creators=creators.map(c=>c.fieldMode===1?{creatorType:c.creatorType,name:c.lastName}:{creatorType:c.creatorType,firstName:c.firstName,lastName:c.lastName});
    out.tags=item.getTags().map(t=>{const tag=apiTag(t);return tag.type===1?{tag:tag.tag,type:1}:{tag:tag.tag};});
    out.collections=(item._data.collections||[]).map(id=>{const c=lookupCollection(id);if(!c)throw Error('Collection key not hydrated');return c.key;});
    out.relations=item.getRelations();
  }else{
    const parent=apiParentKey(item);if(parent)out.parentItem=parent;
    if(item.isNote()){
      out.note=item._new?String(item._data.note||''):item.getNote();
      out.litNoteFormat='markdown';
    }else if(item.isAttachment()){
      // Native attachments are managed copies, never Zotero storage paths.
      out.title=item.getField('title');out.filename=out.title;out.contentType=item.attachmentContentType;
      out.linkMode='imported_file';out.litAttachmentVersion=item._data.attachmentVersion;
    }else if(item.isAnnotation()){
      out.annotationType=item.annotationType;out.annotationText=item.annotationText;
      out.annotationComment=item.annotationComment;out.annotationColor=item.annotationColor;
      out.annotationPageLabel=item.annotationPageLabel;out.annotationPosition=item.annotationPosition;
      out.annotationPositionPrecision=item.annotationPositionPrecision;
      out.annotationStale=item.annotationStale;out.litAttachmentVersion=item._data.attachmentVersion;
    }
  }
  return boundedApiClone(out);
}
function applyItemAPIJSON(item,input,options){
  if(!options||typeof options!=='object'||Array.isArray(options)||Object.keys(options).some(k=>k!=='strict')||
      options.strict!==undefined&&typeof options.strict!=='boolean')throw Error('Unsupported API JSON import options');
  if(!item.isRegularItem())throw Error('API JSON import supports bibliographic items only');
  if(!item._new&&(!Number.isSafeInteger(item._data.revision)||item._data.revision<1))throw Error('API item snapshot not loaded; await Items.getAsync');
  const json=boundedApiClone(input);
  if(!json||typeof json!=='object'||Array.isArray(json))throw Error('Expected bibliographic API JSON object');
  const allowed=new Set([...apiScalarFields,'key','version','itemType','creators','tags','collections','relations']);
  for(const key of Object.keys(json))if(!allowed.has(key))throw Error('Unsupported API JSON field '+key);
  if(Object.hasOwn(json,'key')){
    if(typeof json.key!=='string'||!(/^[A-Z0-9]{8}$/.test(json.key)))throw Error('Invalid API item key');
    if(!item._new&&json.key!==item.key)throw Error('API key cannot change native identity');
  }
  if(Object.hasOwn(json,'version')){
    if(!Number.isSafeInteger(json.version)||json.version<0)throw Error('Invalid API item version');
    if(!item._new&&json.version!==item.version)throw Error('Stale API version');
  }
  const type=typeName(json.itemType??item.itemType);
  if(['note','attachment','annotation'].includes(type))throw Error('Unsupported bibliographic API item type');
  const next={...item._data,itemType:type};
  const dirty=new Set(item._dirty);dirty.add('itemType');
  const supplied=new Map();
  for(const [key,value] of Object.entries(json)){
    if(!apiScalarFields.includes(key))continue;
    if(!actualField(type,key))throw Error('API field not valid for item type '+key);
    const storage=storageField(type,key);
    if(supplied.has(storage))throw Error('Ambiguous duplicate base/actual API field '+key);
    supplied.set(storage,apiScalar(value,storage));
  }
  // Full replacement only of compatible fields. Preserve previous type's
  // unsupported native fields and opaque imported provenance, never clear a
  // credential-redacted old native URL.
  const validStorage=new Set(itemTypeFields(type).map(k=>storageField(type,k)));
  for(const key of validStorage){
    if(key==='url'&&item._data.urlRedacted){
      if(supplied.has(key))throw Error('Hidden native URL requires explicit native editing');
      continue;
    }
    if(supplied.has(key)){next[key]=supplied.get(key);dirty.add(key);}
    else if(key==='title'){next.title='';dirty.add(key);}
    else if(Object.hasOwn(item._data,key)&&(key!=='citationKey'||item._data.citationKeyExplicit||item._dirty.has(key))){next[key]=null;dirty.add(key);}
  }
  next.citationKeyExplicit=typeof next.citationKey==='string'&&!!next.citationKey&&supplied.has('citationKey');
  const array=(key)=>{const v=json[key]??[];if(!Array.isArray(v)||v.length>1000)throw Error('Invalid API array '+key);return v;};
  next.creators=array('creators').map(apiCreator);if(next.creators.some(c=>!validCreator(type,c.creatorType)))throw Error('API creator role not valid for item type');dirty.add('creators');
  const tagNames=new Map();next.tags=[];
  for(const raw of array('tags')){
    const t=apiTag(raw);
    if(tagNames.has(t.tag)){if(tagNames.get(t.tag)!==t.type)throw Error('Conflicting API tag types');continue;}
    tagNames.set(t.tag,t.type);next.tags.push(t);
  }dirty.add('tags');
  const collectionKeys=new Set();next.collections=[];next.collectionObjects=[];
  for(const key of array('collections')){
    if(typeof key!=='string'||key.length!==8)throw Error('Invalid API collection key');
    const c=lookupCollection(key);
    if(!c||c.key!==key)throw Error('Collection key not authorized/hydrated');
    if(collectionKeys.has(key))continue;collectionKeys.add(key);
    next.collections.push(c._data.id);next.collectionObjects.push(c._data);
  }dirty.add('collections');
  const graph=json.relations??{};
  if(!graph||typeof graph!=='object'||Array.isArray(graph)||Object.keys(graph).length>32)throw Error('Invalid API relations');
  next.relations={};
  for(const [predicate,raw] of Object.entries(graph)){
    if(!apiRelations.has(predicate))throw Error('Unsupported API relation predicate');
    const targets=typeof raw==='string'?[raw]:raw;
    if(!Array.isArray(targets)||targets.length>1000)throw Error('Invalid API relation targets');
    const normalized=new Set();
    for(const target of targets){
      if(typeof target!=='string'||!target||Buffer.byteLength(target)>4096||/[\x00-\x1f\x7f]/.test(target))throw Error('Invalid API relation target');
      if(target.startsWith('lit://items/')){
        const native=target.slice(12),other=objects.get(native);
        if(!other||!other.isRegularItem()||other.nativeID!==native)throw Error('Relation target not authorized/hydrated');
        normalized.add(target);
      }else if(/^https?:\/\//.test(target)){
        let u;try{u=new URL(target);}catch(_){throw Error('Invalid external relation');}
        if(!u.hostname||u.username||u.password||target.includes('@')||target.includes('\\'))throw Error('Unsafe external relation');
        normalized.add(target);
      }else{
        const other=cached(target);
        if(!other.isRegularItem()||!other.nativeID)throw Error('Relation target not authorized/hydrated');
        normalized.add('lit://items/'+other.nativeID);
      }
    }
    next.relations[predicate]=[...normalized];
  }dirty.add('relations');
  // All validation completed. The source key/version are never adopted; the
  // current local dirty revision survives until explicit native save/reload.
  item._data=next;item._dirty=dirty;
}
function deterministicKey(seed){const bytes=crypto.createHash('sha256').update(seed).digest();let n=0;for(let i=0;i<5;i++)n=n*256+bytes[i];const alphabet='23456789ABCDEFGHJKLMNPQRSTUVWXYZ';let out='';for(let i=0;i<8;i++){out+=alphabet[n%32];n=Math.floor(n/32);}return out;}
function numericAlias(seed){const b=crypto.createHash('sha256').update(seed).digest();return Number((b.readBigUInt64BE(0)&((1n<<53n)-1n))||1n);}
for(const key of FIELDS){if(!(key in Item.prototype)&&key!=='itemType')Object.defineProperty(Item.prototype,key,{get(){return this.getField(key)},set(v){this.setField(key,v)}});}
// A queue is a capability-local buffer of **acknowledged native events**.
// No plugin-supplied event is accepted and no queue is a DB transaction.
const notifierQueues=new WeakMap();let notifierQueueCount=0,notifierEventSequence=0;
const MAX_NOTIFIER_QUEUES=64,MAX_QUEUED_EVENTS=256;
class NotifierQueue{
  constructor(options={}){
    if(!options||typeof options!=='object'||Array.isArray(options)||Reflect.ownKeys(options).length)throw Error('Unsupported notifier queue options');
    if(notifierQueueCount>=MAX_NOTIFIER_QUEUES)throw Error('Notifier queue budget exceeded');
    notifierQueueCount++;notifierQueues.set(this,{state:'open',pending:0,events:[]});
    Object.freeze(this);
  }
}
function saveQueue(options){
  if(options===undefined)return null;
  if(!options||typeof options!=='object'||Array.isArray(options))throw Error('Unsupported native save options');
  const descriptors=Object.getOwnPropertyDescriptors(options);
  const keys=Reflect.ownKeys(descriptors);
  if(keys.some(k=>k!=='notifierQueue'||!Object.hasOwn(descriptors[k],'value')))throw Error('Unsupported native save option; only notifierQueue is supported');
  if(!keys.length)return null;
  const q=descriptors.notifierQueue.value;
  if(!notifierQueues.has(q))throw Error('Invalid native notifier queue');
  if(notifierQueues.get(q).state!=='open')throw Error('Notifier queue is already closed');
  return q;
}
function reserveEvent(q){
  if(!q)return null;
  const state=notifierQueues.get(q);
  if(!state||state.state!=='open'||state.events.length+state.pending>=MAX_QUEUED_EVENTS)throw Error('Notifier queue unavailable or full');
  state.pending++;let done=false;
  return {
    complete(event){
      if(done)return;done=true;state.pending--;
      // This event came from the native write receipt, not the plugin.
      state.events.push({sequence:++notifierEventSequence,event});
    },
    cancel(){if(!done){done=true;state.pending--;}}
  };
}
function queueStates(input){
  const queues=Array.isArray(input)?input:[input];
  if(!queues.length||queues.length>MAX_NOTIFIER_QUEUES||new Set(queues).size!==queues.length)throw Error('Invalid notifier queue list');
  return queues.map(q=>{
    const state=notifierQueues.get(q);
    if(!state||state.state!=='open'||state.pending!==0)throw Error('Notifier queue closed or native saves still pending');
    return state;
  });
}
async function commitNotifier(input){
  const states=queueStates(input);
  const events=[];
  for(const state of states){state.state='committed';events.push(...state.events);state.events=[];}
  events.sort((a,b)=>a.sequence-b.sequence);
  // Coalesce only adjacent like events; preserve acknowledged action order
  // across native commits. Numeric aliases remain paired with native IDs.
  const groups=[];
  for(const entry of events){
    const e=entry.event;if(!e)continue;
    let last=groups[groups.length-1];
    if(!last||last.action!==e.action||last.type!==e.type){last={action:e.action,type:e.type,ids:[],numericIds:[]};groups.push(last);}
    for(let i=0;i<e.ids.length;i++){
      if(last.ids.includes(e.ids[i]))continue;
      last.ids.push(e.ids[i]);last.numericIds.push(e.numericIds[i]);
    }
  }
  let delivered=0;
  for(const e of groups)delivered+=await notify(e);
  return delivered;
}
function resetNotifier(input){
  for(const state of queueStates(input)){state.state='discarded';state.events=[];}
}
async function notify(event){
  if(!event)return 0;let count=0;
  const type=legacy&&['note','attachment','annotation'].includes(event.type)?'item':event.type;
  const ids=legacy&&type!=='tab'?(event.numericIds||event.ids.map(id=>objects.get(id)?.itemID||numericAlias('item:'+id))):event.ids;
  // Snapshot registration order per event. New registrations inside a
  // callback never extend the same delivery; unregister takes effect before
  // a later callback, and mutable ID arrays cannot poison another observer.
  for(const [id,o] of [...observers.entries()]){if(observers.get(id)!==o||!o.types.includes(type))continue;try{await o.observer.notify(event.action,type,[...ids],{});count++;}catch(_){}}

  return count;
}
// Exact native collection membership snapshots. Synchronous Zotero API
// reads only the startup-selected collection; arbitrary live queries use
// the separate async extension and do not refresh the startup snapshot.
let collectionItemsSnapshot=null;
function canonicalCollection(c){
  return !!c&&canonicalCollections.get(c._data.id)===c&&lookupCollection(c._data.id)===c&&
    lookupCollection(c.key)===c&&lookupCollection(c.collectionID)===c;
}
function collectionItemReference(item){
  return Object.freeze({nativeID:item.nativeID,revision:item.version,key:item.key,numericId:item.numericId});
}
function validateCollectionRows(collection,row,max){
  const id=collection._data.id;
  if(!row||row.collectionID!==id||!Array.isArray(row.items)||row.items.length>1000||
     Buffer.byteLength(JSON.stringify(row))>max)throw Error('Invalid native collection snapshot');
  const ids=new Set(),keys=new Set(),numeric=new Set();
  for(const dto of row.items){
    if(!dto||dto.kind!=='item'||dto.libraryID!==1||typeof dto.nativeID!=='string'||!dto.nativeID||
      dto.id!==dto.nativeID||dto.nativeID.length>128||!Number.isSafeInteger(dto.revision)||dto.revision<1||
      ['note','attachment','annotation'].includes(dto.itemType)||
      typeof dto.key!=='string'||!/^[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}$/.test(dto.key)||!Number.isSafeInteger(dto.numericId)||dto.numericId<1||
      !Array.isArray(dto.collections)||!dto.collections.includes(id)||
      ids.has(dto.nativeID)||keys.has(dto.key)||numeric.has(dto.numericId))throw Error('Invalid collection item identity');
    ids.add(dto.nativeID);keys.add(dto.key);numeric.add(dto.numericId);
    const old=objects.get(dto.nativeID);
    if(old&&(old.nativeID!==dto.nativeID||old._dirty.size||old._saving||old.version>dto.revision||old.key!==dto.key||old.numericId!==dto.numericId))
      throw Error('Collection item changed or pending local edits');
    for(const alias of [dto.nativeID,dto.key,dto.numericId]){
      if(aliases.has(String(alias))&&aliases.get(String(alias))!==old)throw Error('Ambiguous collection item alias');
    }
  }
  return row.items.map(materialize);
}
function installCollectionItems(host){
  collectionItemsSnapshot=null;
  const row=host?.collectionItemsSnapshot;
  if(row===undefined)return;
  const c=lookupCollection(host.selectedCollection);
  if(!canonicalCollection(c)||row.collectionID!==c._data.id||
     !Array.isArray(row.items)||row.items.length>64)throw Error('Invalid selected collection snapshot');
  const items=validateCollectionRows(c,row,128*1024);
  collectionItemsSnapshot=Object.freeze({collectionID:c._data.id,
    items:items.map(collectionItemReference)});
}
class CollectionView{
  constructor(data){this._data=data;}
  get id(){return legacy?this._data.numericId:this._data.id;}
  get parentID(){return legacy?this._data.parentNumericId||false:this._data.parentID||false;}
  get collectionID(){return this._data.numericId;}
  get key(){return this._data.key;}
  get name(){return this._data.name;}
  get libraryID(){return 1;}
  get path(){return this._data.path;}
  getChildCollections(asIDs=false){
    if(typeof asIDs!=='boolean')throw Error('Invalid child collection flag');
    const all=Collections.getByLibrary(1);
    if(!all.includes(this))throw Error('Collection not in hydrated scoped catalog');
    const children=all.filter(c=>c.parentID===this.id);
    return asIDs?children.map(c=>c.id):children;
  }
  async getChildCollectionsAsync(asIDs=false){
    if(typeof asIDs!=='boolean'||canonicalCollections.get(this._data.id)!==this)throw Error('Expected canonical collection and boolean flag');
    const children=(await bridge('collections.children',{parentID:this._data.id})).map(cacheCollection);
    return asIDs?children.map(c=>c.id):children;
  }
  getChildItems(asIDs=false,...unsupported){
    if(typeof asIDs!=='boolean'||unsupported.length||!canonicalCollection(this))
      throw Error('Expected canonical collection and boolean flag');
    const snapshot=collectionItemsSnapshot;
    if(!snapshot||snapshot.collectionID!==this._data.id)throw Error('Collection not in complete startup snapshot; use getChildItemsAsync');
    const expected=new Set(snapshot.items.map(ref=>ref.nativeID));
    for(const item of objects.values()){
      if(item.isRegularItem()&&item._data.collections?.includes(this._data.id)&&!expected.has(item.nativeID))
        throw Error('Collection startup snapshot changed; use getChildItemsAsync');
    }
    const rows=snapshot.items.map(ref=>{
      const item=objects.get(ref.nativeID);
      if(!item||item.nativeID!==ref.nativeID||item.key!==ref.key||item.numericId!==ref.numericId||
         aliases.get(ref.key)!==item||aliases.get(String(ref.numericId))!==item||
         item._dirty.size||item._saving||item.version!==ref.revision||
         !item._data.collections?.includes(this._data.id))throw Error('Collection startup snapshot changed; use getChildItemsAsync');
      return item;
    });
    return asIDs?rows.map(item=>item.id):rows;
  }
  async getChildItemsAsync(asIDs=false,...unsupported){
    if(typeof asIDs!=='boolean'||unsupported.length||!canonicalCollection(this))
      throw Error('Expected canonical collection and boolean flag');
    const id=this._data.id;
    const response=await bridge('collections.itemsExact',{collectionID:id});
    if(!canonicalCollection(this)||this._data.id!==id)throw Error('Collection changed during query');
    const rows=validateCollectionRows(this,response,512*1024);
    if(collectionItemsSnapshot?.collectionID===id&&
      JSON.stringify(collectionItemsSnapshot.items)!==JSON.stringify(rows.map(collectionItemReference)))
      collectionItemsSnapshot=null;
    return asIDs?rows.map(item=>item.id):rows;
  }
  hasItem(itemOrID,...unsupported){if(unsupported.length)throw Error('Unsupported collection membership flags');return directMembership(exactMembershipObject(itemOrID),this).member;}
  async hasItemAsync(itemOrID,...unsupported){if(unsupported.length)throw Error('Unsupported collection membership flags');return readDirectMembership(exactMembershipObject(itemOrID),this);}
  async addItem(id,options){saveQueue(options);const i=await Items.getAsync(id);i.addToCollection(this.id);await i.saveTx(options);}
  async removeItem(id,options){saveQueue(options);const i=await Items.getAsync(id);i.removeFromCollection(this.id);await i.saveTx(options);}
  async addItems(ids,options){saveQueue(options);if(!Array.isArray(ids)||ids.length>1000)throw Error('Collection write batch exceeds budget');for(const id of ids)await this.addItem(id,options);}
  async removeItems(ids,options){saveQueue(options);if(!Array.isArray(ids)||ids.length>1000)throw Error('Collection write batch exceeds budget');for(const id of ids)await this.removeItem(id,options);}
}
function cacheCollection(dto){let c=canonicalCollections.get(dto.id);if(!c)c=new CollectionView(dto);else c._data=dto;canonicalCollections.set(dto.id,c);for(const id of [dto.id,dto.path,dto.membership,dto.numericId,dto.key]){if(id==null)continue;const key=String(id);if(!collections.has(key)||collections.get(key)===c)collections.set(key,c);else collections.set(key,null);}return c;}
function lookupCollection(id){return collections.get(String(id))||false;}
function exactItemKey(libraryID,key){
  if(libraryID!==1||typeof key!=='string'||!/^[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}$/.test(key))throw Error('Canonical native library item key required');
}
function cachedItemKey(libraryID,key){
  exactItemKey(libraryID,key);
  const item=cached(key);
  if(item.key!==key||objects.get(item.nativeID)!==item)throw Error('Canonical item key required');
  return item;
}
async function queryItemKey(libraryID,key,expectedRevision){
  exactItemKey(libraryID,key);
  if(expectedRevision!==null&&(!Number.isSafeInteger(expectedRevision)||expectedRevision<1))throw Error('Exact item revision required');
  const before=aliases.get(key);
  if(before===null||(before&&(before.key!==key||before._dirty.size||before._saving)))throw Error('Ambiguous or pending local item key');
  const dto=await bridge('items.key',{libraryID,key,expectedRevision});
  if(dto?.key!==key||dto?.libraryID!==1||typeof dto.nativeID!=='string'||!dto.nativeID||dto.id!==dto.nativeID||!Number.isSafeInteger(dto.revision)||dto.revision<1||!['item','note','attachment','annotation'].includes(dto.kind)||expectedRevision!==null&&dto.revision!==expectedRevision||Buffer.byteLength(JSON.stringify(dto))>512*1024)throw Error('Invalid native item key response');
  const existing=objects.get(dto.nativeID),alias=aliases.get(key);
  if(alias===null||(alias&&alias!==existing)||(before&&before!==existing)||(existing&&(existing._dirty.size||existing._saving||existing.version>dto.revision||existing.key!==key)))throw Error('Item key changed or has pending local changes');
  return materialize(dto);
}
// Cached synchronous ancestry never guesses unhydrated or stale identities.
// The separate asynchronous method proves the complete chain in one native read.
function topLevelRequest(item){
  const uri=canonicalUriItem(item), parsed=parseItemURI(uri);
  if(!parsed||item._data.annotationStale===true)throw Error('Top-level lookup requires a clean saved canonical item');
  const {id,unit,kind}=parsed,version=item.version;
  const parent=kind==='item'?null:item._data.parentNativeID;
  const attachmentVersion=['attachment','annotation'].includes(kind)?item._data.attachmentVersion:null;
  if(kind==='item'&&(!item.isRegularItem()||item._data.parentNativeID)||
    ['note','attachment'].includes(kind)&&parent!==unit||
    kind==='annotation'&&(!localUuid.test(parent)||parent===id||parent===unit)||
    attachmentVersion!==null&&(!Number.isSafeInteger(attachmentVersion)||attachmentVersion<1))throw Error('Invalid native ancestry');
  return {id,expectedRevision:version,expectedRoot:unit,expectedParent:parent,attachmentVersion};
}
function cachedTopLevel(item){
  const req=topLevelRequest(item),root=objects.get(req.expectedRoot);
  if(!root||!canonicalUriItem(root)||!root.isRegularItem()||root.version!==req.expectedRevision)throw Error('Root not hydrated at exact revision; await getTopLevelItemAsync');
  if(root===item)return root;
  const rows=item.isNote()?root._data.notes:root._data.attachments;
  const childId=item.isAnnotation()?req.expectedParent:req.id;
  if(!Array.isArray(rows)||rows.filter(row=>row.nativeID===childId).length!==1)throw Error('Current child not found in cached root');
  if(item.isAnnotation()){
    const att=objects.get(childId);
    if(!att||!canonicalUriItem(att)||!att.isAttachment()||att.version!==req.expectedRevision||
      att._data.parentNativeID!==req.expectedRoot||att._data.attachmentVersion!==req.attachmentVersion||rows.find(row=>row.nativeID===childId).attachmentVersion!==req.attachmentVersion)throw Error('Annotation attachment not hydrated at exact version');
  }else if(item.isAttachment()&&rows.find(row=>row.nativeID===childId).attachmentVersion!==req.attachmentVersion)throw Error('Attachment snapshot changed');
  return root;
}
function topLevelInputs(items){
  if(!Array.isArray(items)||items.length>128)throw Error('Top-level lookup requires up to 128 items');
  return items.map(item=>({item,root:cachedTopLevel(item)}));
}
const Items=Object.freeze({
  getTopLevel(items){return [...new Set(topLevelInputs(items).map(row=>row.root))];},
  keepTopLevel(items){const rows=topLevelInputs(items),selected=new Set(rows.map(row=>row.item));return rows.filter(row=>row.item===row.root||!selected.has(row.root)).map(row=>row.item);},
  get(id){return Array.isArray(id)?id.map(cached):cached(id);},
  async getAsync(id){if(Array.isArray(id)){if(id.length>1000)throw Error('Item fetch budget exceeded');const out=[];for(const x of id)out.push(await Items.getAsync(x));return out;}return materialize(await bridge('items.get',{id}));},
  async getByLibraryAndKeyAsync(libraryID,key){return queryItemKey(libraryID,key,null);},
  async getByLibraryAndKeyExactAsync(libraryID,key,revision){if(!Number.isSafeInteger(revision)||revision<1)throw Error('Exact item revision required');return queryItemKey(libraryID,key,revision);},
  getByLibraryAndKey(libraryID,key){return cachedItemKey(libraryID,key);},
  getIDFromLibraryAndKey(libraryID,key){return cachedItemKey(libraryID,key).id;},
  async getIDFromLibraryAndKeyAsync(libraryID,key){return (await Items.getByLibraryAndKeyAsync(libraryID,key)).id;},
  getFirstCreatorFromData(typeOrData,creators){const source=creators??typeOrData;const arr=Array.isArray(source)?source:source?.creators||[];const c=creatorValue(arr.find(x=>creatorValue(x).creatorType==='author')||arr[0]||'');return c.lastName||c.firstName||'';},
  async getObjectVersions(libraryID=1,keys=null){checkLibrary(libraryID);return bridge("items.versions",{keys});},
  async reload(ids,dataTypes=null,reloadUnchanged=false){
    const list=Array.isArray(ids)?ids:[ids];
    if(list.length>100||typeof reloadUnchanged!=='boolean')throw Error('Item reload budget/flag invalid');
    const supported=['primaryData','creators','tags','annotation','itemData','note','childItems','collections','relations'];
    if(dataTypes!==null&&(!Array.isArray(dataTypes)||dataTypes.length>supported.length||dataTypes.some(t=>!supported.includes(t))))throw Error('Unsupported reload projection');
    const saved=[...new Set(list.map(cached))];
    // Partial discard could advance a revision while preserving unrelated
    // dirty changes, incorrectly allowing a stale draft to save. Reject
    // rather than pretending to emulate Zotero partial reload semantics.
    for(const item of saved){
      if(!item.nativeID||item._new)throw Error('Saved canonical item required');
      item._assertEditable();
      if(item._dirty.size&&dataTypes!==null)throw Error('Partial reload of dirty native draft is unsupported; explicit full reload required');
    }
    for(const item of saved){
      item._assertEditable();
      if(item._dirty.size&&dataTypes!==null)throw Error('Partial reload of dirty native draft is unsupported');
      if(!reloadUnchanged&&!item._dirty.size)continue;
      item._saving=true;
      let dto;
      try{dto=await bridge('items.get',{id:item.nativeID});if((dto.nativeID||dto.id)!==item.nativeID||!Number.isSafeInteger(dto.revision)||dto.revision<1)throw Error('Invalid native reload snapshot');}
      finally{item._saving=false;}
      // Explicit full reload discards only this local draft after native
      // scoped read succeeds. No other operation can change it in between.
      item._dirty.clear();materialize(dto);
    }
    return true;
  },
  async loadDataTypes(items,dataTypes){
    const supported=['primaryData','creators','tags','annotation','itemData','note','childItems','collections','relations'];
    if(!Array.isArray(items)||items.length>100)throw Error('Scoped item hydration limit exceeded');
    const types=dataTypes===undefined?supported:dataTypes;
    if(!Array.isArray(types)||types.length>supported.length||types.some(t=>!supported.includes(t)))throw Error('Unsupported native item data type');
    // These projections are eager, but recheck each canonical saved item
    // through the permission-scoped native host. Preserve unsaved local edits.
    for(const item of items){if(!(item instanceof Item)||!item.nativeID||objects.get(item.nativeID)!==item)throw Error('Expected canonical saved item');}
    for(const item of items){
      await Items.getAsync(item.nativeID);
      if(types.includes('note')&&item.isNote()&&item._data.noteTruncated)throw Error('Note exceeds compatibility projection budget');
      if(types.includes('annotation')&&item.isAnnotation()&&item._data.annotationTruncated)throw Error('Annotation exceeds compatibility projection budget');
    }
  },

  async getAll(libraryID=1,_onlyTopLevel=true,_includeDeleted=false,asIDs=false){
    checkLibrary(libraryID);if([_onlyTopLevel,_includeDeleted,asIDs].some(v=>typeof v!=='boolean'))throw Error('Invalid item enumeration flag');if(_includeDeleted)throw Error('Deleted items not exposed');
    let offset=0,out=[];
    while(offset!==null){const page=await bridge('items.page',{offset,onlyTopLevel:_onlyTopLevel,asIDs});if(page.total>1000)throw Error('getAll exceeds compatibility budget; use Search');for(const dto of page.items){out.push(asIDs?(legacy?dto.numericId:dto.nativeID):materialize(dto));}if(out.length>1000||page.next!==null&&page.next<=offset)throw Error('Item enumeration did not advance');offset=page.next;}
    return out;
  },
  async search(query){return (await bridge('items.search',{query:String(query)})).map(materialize);}
});
// Scoped per-invocation tag cache. A guessed ID is never used as a raw
// database key: native queries recompute exact IDs from authorized manifests.
function cacheTag(name,nativeID){
  if(typeof name!=='string'||!name||Buffer.byteLength(name)>4096)return;
  const id=numericAlias('tag:'+name);
  if(nativeID!==undefined&&nativeID!==id)throw Error('Invalid native tag identity');
  const previous=tagNamesByID.get(id);
  if(previous!==undefined&&previous!==name){
    if(previous!==null)tagIDsByName.set(previous,null);
    tagNamesByID.set(id,null);tagIDsByName.set(name,null);
  }else if(!tagNamesByID.has(id)){
    if(tagNamesByID.size>=4000)throw Error('Tag cache exceeds compatibility budget');
    tagNamesByID.set(id,name);tagIDsByName.set(name,id);
  }
}
async function scopedTagList(params){
  const rows=await bridge('tags.list',params);
  return rows.map(t=>{cacheTag(t.tag,t.tagID);return t.type===1?{tag:t.tag,type:1}:{tag:t.tag};});
}
const Tags=Object.freeze({
  async getAll(libraryID=1,types=null){checkLibrary(libraryID);return scopedTagList({types});},
  async getAllWithin(options={}){
    if(!options||typeof options!=='object'||Array.isArray(options)||Object.keys(options).some(k=>!['libraryID','types','tagIDs'].includes(k)))throw Error('Only typed local library/tag filters supported; no temporary table');
    checkLibrary(options.libraryID);return scopedTagList({types:options.types??null,tagIDs:options.tagIDs??null});
  },
  async search(text=''){return scopedTagList({query:String(text)});},
  getID(name){if(arguments.length!==1||typeof name!=='string')throw Error('Expected a tag name');return tagIDsByName.get(name)||false;},
  getName(id){return Number.isSafeInteger(id)?tagNamesByID.get(id)||false:false;},
  async getTagItems(libraryID,tagID){
    checkLibrary(libraryID);
    if(!Number.isSafeInteger(tagID)||tagID<=0)throw Error('Invalid synthetic tag ID');
    const rows=await bridge('tags.items',{tagID});
    return rows.map(r=>legacy?r.numericId:r.nativeID);
  },
});
function exactCollectionKey(libraryID,key){
  if(libraryID!==1||typeof key!=='string'||!/^[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{8}$/.test(key))throw Error('Canonical native library collection key required');
}
function cachedCollectionKey(libraryID,key){
  exactCollectionKey(libraryID,key);
  const c=collections.get(key);
  if(c===undefined)return false;
  if(!canonicalCollection(c)||c.key!==key)throw Error('Canonical collection key unavailable');
  return c;
}
async function queryCollectionKey(libraryID,key){
  exactCollectionKey(libraryID,key);
  const before=collections.get(key);
  if(before===null||(before&&(!canonicalCollection(before)||before.key!==key)))throw Error('Ambiguous collection key');
  const dto=await bridge('collections.key',{libraryID,key});
  if(dto===false){
    // A complete live scan disproved this old scoped identity. The async
    // result has no authority over unrelated cache identities.
    if(before&&collections.get(key)===before){
      for(const [alias,value] of collections)if(value===before)collections.delete(alias);
      if(canonicalCollections.get(before._data.id)===before)canonicalCollections.delete(before._data.id);
      if(collectionsHydrated)collectionsHydrated=collectionsHydrated.filter(c=>c!==before);
      if(collectionItemsSnapshot?.collectionID===before._data.id)collectionItemsSnapshot=null;
    }
    return false;
  }
  if(!dto||dto.key!==key||dto.libraryID!==1||typeof dto.id!=='string'||!dto.id||
     typeof dto.membership!=='string'||!dto.membership||typeof dto.path!=='string'||typeof dto.name!=='string'||
     !Number.isSafeInteger(dto.numericId)||dto.numericId<1||
     Buffer.byteLength(JSON.stringify(dto))>64*1024)throw Error('Invalid native collection key response');
  const existing=canonicalCollections.get(dto.id);
  if(before&&before!==existing||existing&&(!canonicalCollection(existing)||existing.key!==key||existing.collectionID!==dto.numericId))
    throw Error('Collection key identity changed');
  for(const id of [dto.id,dto.path,dto.membership,dto.numericId,key]){
    const alias=collections.get(String(id));
    if(alias!==undefined&&alias!==existing)throw Error('Ambiguous collection identity');
  }
  return cacheCollection(dto);
}
function exactMembershipItem(id){
  if(!(typeof id==='string'||Number.isSafeInteger(id)))throw Error('Collection item unavailable or changed');
  let item;try{item=cached(id);}catch(_){throw Error('Collection item unavailable or changed');}
  if(!(item instanceof Item)||!item.isRegularItem()||item._data.kind!=='item'||item.id!==id||item._new||item._dirty.size||item._saving||
    objects.get(item.nativeID)!==item||aliases.get(item.nativeID)!==item||aliases.get(item.key)!==item||aliases.get(String(item.numericId))!==item||
    !Number.isSafeInteger(item.version)||item.version<1)throw Error('Collection item unavailable or changed');
  return item;
}
// Single-item direct membership needs only the requested item's complete
// clean snapshot, not a complete collection-wide cached enumeration.
function exactMembershipCollection(id){
  if(!(typeof id==='string'||Number.isSafeInteger(id)))throw Error('Collection membership unavailable');
  const col=lookupCollection(id);
  if(!col||col.id!==id)throw Error('Collection membership unavailable');
  return col;
}
function exactMembershipObject(input){
  return input instanceof Item?input:exactMembershipItem(input);
}
function directMembership(item,col){
  if(!(item instanceof Item)||exactMembershipItem(item.id)!==item||!canonicalUriItem(item)||
     !(col instanceof CollectionView)||!canonicalCollection(col)||col._data.historical===true)
    throw Error('Collection membership unavailable or changed');
  const row=col._data,seed='collection:'+row.membership;
  if(row.libraryID!==1||typeof row.id!=='string'||!row.id||row.id.length>4096||
    typeof row.membership!=='string'||!row.membership||row.key!==deterministicKey(seed)||row.numericId!==numericAlias(seed)||
    !Array.isArray(item._data.collections)||!Array.isArray(item._data.collectionObjects))throw Error('Invalid collection membership snapshot');
  // The cached direct identities and their native collection descriptors
  // must agree. Never treat a key/path or the parent's collection as a member.
  const ids=item._data.collections.filter(id=>id===row.id),
        descriptors=item._data.collectionObjects.filter(c=>c?.id===row.id);
  if(ids.length!==descriptors.length||ids.length>1||
    descriptors.some(c=>c.membership!==row.membership||c.key!==row.key||c.numericId!==row.numericId||c.historical===true))
    throw Error('Collection membership snapshot changed; reload item');
  return {item:{id:item.nativeID,revision:item.version},collection:{id:row.id,key:row.key,numericId:row.numericId},member:ids.length===1};
}
async function readDirectMembership(item,col){
  const exact=directMembership(item,col),result=await bridge('collections.hasItem',{item:exact.item,collection:exact.collection});
  if(typeof result!=='boolean'||JSON.stringify(directMembership(item,col))!==JSON.stringify(exact)||result!==exact.member)
    throw Error('Collection membership changed; reload item');
  return result;
}
async function getCollectionsContainingItems(itemIDs,asIDs=false,...unsupported){
  if(!Array.isArray(itemIDs)||itemIDs.length>128||typeof asIDs!=='boolean'||unsupported.length)throw Error('Invalid collection membership query');
  const members=[...new Set(itemIDs.map(exactMembershipItem))];
  if(!members.length)return [];
  const refs=members.map(item=>({item,id:item.id,nativeID:item.nativeID,revision:item.version,key:item.key,numericId:item.numericId}));
  const rows=await bridge('collections.containingItems',{items:refs.map(r=>({id:r.nativeID,revision:r.revision}))});
  for(const r of refs){
    const current=exactMembershipItem(r.id);
    if(current!==r.item||current.nativeID!==r.nativeID||current.version!==r.revision||current.key!==r.key||current.numericId!==r.numericId)throw Error('Collection item unavailable or changed');
  }
  if(!Array.isArray(rows)||rows.length>1000||Buffer.byteLength(JSON.stringify(rows))>128*1024)throw Error('Invalid native collection membership response');
  // Validate the whole result before hydrating any cache object. Current
  // native membership identity must agree with every known requested row.
  const seen=new Map();
  for(const dto of rows){
    if(!dto||dto.libraryID!==1||dto.historical===true||typeof dto.id!=='string'||!dto.id||typeof dto.membership!=='string'||!dto.membership||
      typeof dto.path!=='string'||typeof dto.name!=='string'||dto.key!==deterministicKey('collection:'+dto.membership)||
      dto.numericId!==numericAlias('collection:'+dto.membership)||!members.every(item=>item._data.collections?.includes(dto.id)))throw Error('Invalid native collection membership response');
    const existing=canonicalCollections.get(dto.id);
    if(existing&&(!canonicalCollection(existing)||existing.key!==dto.key||existing.collectionID!==dto.numericId||existing._data.membership!==dto.membership))throw Error('Ambiguous collection membership response');
    for(const raw of [dto.id,dto.path,dto.membership,dto.numericId,dto.key]){
      const alias=String(raw),prior=seen.get(alias);
      if(prior!==undefined&&prior!==dto.id)throw Error('Ambiguous collection membership response');
      seen.set(alias,dto.id);
      if(collections.has(alias)&&collections.get(alias)!==existing)throw Error('Ambiguous collection membership response');
    }
  }
  if(new Set(rows.map(dto=>dto.id)).size!==rows.length)throw Error('Ambiguous collection membership response');
  const result=rows.map(cacheCollection);
  return asIDs?result.map(c=>c.id):result;
}
let collectionsHydrated=null;
const Collections=Object.freeze({
  getCollectionsContainingItems,
  async getAll(libraryID=1){checkLibrary(libraryID);const rows=(await bridge('collections.list')).map(cacheCollection);collectionsHydrated=rows;return rows;},
  getByLibrary(libraryID=1){checkLibrary(libraryID);if(!collectionsHydrated)throw Error('Collections not loaded; await Collections.getAll()');return [...collectionsHydrated];},
  async getByLibraryAsync(libraryID=1){return Collections.getAll(libraryID);},
  getByParent(parentID){const all=Collections.getByLibrary(1);if(!parentID)return all.filter(c=>!c.parentID);const parent=Collections.get(parentID);return all.filter(c=>c.parentID===parent.id);},
  async getByParentAsync(parentID){await Collections.getAll();return Collections.getByParent(parentID);},

  get(id){const c=lookupCollection(id);if(!c)throw Error('Collection not cached; await getAsync');return c;},
  async getAsync(id){if(!lookupCollection(id))await Collections.getAll();return lookupCollection(id);},
  getByLibraryAndKey(libraryID,key,...unsupported){if(unsupported.length)throw Error('Collection key options unsupported');return cachedCollectionKey(libraryID,key);},
  async getByLibraryAndKeyAsync(libraryID,key,...unsupported){if(unsupported.length)throw Error('Collection key options unsupported');return queryCollectionKey(libraryID,key);},
  getIDFromLibraryAndKey(libraryID,key,...unsupported){if(unsupported.length)throw Error('Collection key options unsupported');return cachedCollectionKey(libraryID,key)?.id||false;},
  async getIDFromLibraryAndKeyAsync(libraryID,key,...unsupported){if(unsupported.length)throw Error('Collection key options unsupported');return (await queryCollectionKey(libraryID,key))?.id||false;}
});
class Search{
  constructor(){this.libraryID=1;this.conditions=[];}
  addCondition(field,operator,value=null){this.conditions.push({field:String(field),operator:String(operator),value: value===null?null:typeof value==='number'?value:String(value)});return this.conditions.length-1;}
  removeCondition(i){this.conditions.splice(i,1);}
  async search(){checkLibrary(this.libraryID);const rows=await bridge('items.searchConditions',{libraryID:this.libraryID,conditions:this.conditions});return rows.map(x=>legacy?x.numericId:x.id);}
}
const Pane=Object.freeze({getSelectedItems(asIDs=false){return selected.map(x=>asIDs?x.id:x);},getSelectedLibraryID(){return 1;},getSelectedCollection(){return selectedCollection?lookupCollection(selectedCollection):false;}});
// Own-package URI resolver. Never translates to a caller-controlled filesystem
// path or lets a script load another installed plugin / Gecko resource.
function normalizedPackageRelative(raw, directory=false){
  if(typeof raw!=='string'||raw.length>2048)throw Error('Invalid package URI');
  let decoded;try{decoded=decodeURIComponent(raw);}catch(_){throw Error('Malformed package URI');}
  decoded=decoded.replace(/^\/+/, '');
  if(directory)decoded=decoded.replace(/\/+$/, '');
  if(!decoded&&directory)return '';
  const parts=decoded.split('/');
  if(!parts.length||parts.some(p=>!p||p==='.'||p==='..'||/[\\:\x00-\x1f\x7f%]/.test(p)))throw Error('Unsafe package URI');
  return parts.join('/');
}
function packageRelative(uri,directory=false){
  const text=typeof uri==='string'?uri:uri?.spec;
  if(typeof text!=='string'||!packageRoot||!packagePrefix)throw Error('Invalid own-package URI');
  if(text.startsWith(packagePrefix))return normalizedPackageRelative(text.slice(packagePrefix.length),directory);
  const match=/^chrome:\/\/([a-zA-Z0-9._-]+)\/content\/(.*)$/.exec(text);
  if(match){const base=chromeAliases.get(match[1].toLowerCase());if(base===undefined)throw Error('Unregistered own-package chrome content alias');const leaf=normalizedPackageRelative(match[2],directory);return [base,leaf].filter(Boolean).join('/');}
  throw Error('Only this plugin package URI is available');
}
function packagePath(uri,directory=false){
  const rel=packageRelative(uri,directory),target=path.resolve(packageRoot,rel);
  const actual=fs.realpathSync(target);
  if(actual!==packageRoot&&!actual.startsWith(packageRoot+path.sep))throw Error('Package path escaped its snapshot');
  const stat=fs.statSync(actual);
  if(directory?!stat.isDirectory():!stat.isFile())throw Error('Not an own-package '+(directory?'directory':'file'));
  return {actual,rel,size:stat.size};
}
function packageRead(uri,max=4*1024*1024){
  const {actual,size}=packagePath(uri);
  if(size>max||++packageLoads>128||packageBytes+size>32*1024*1024)throw Error('Package read budget exceeded');
  const bytes=fs.readFileSync(actual);
  if(bytes.length!==size||bytes.length>max)throw Error('Package file changed');
  packageBytes+=bytes.length;
  return bytes;
}
function ownPackageUri(spec){
  const relative=packageRelative(spec,String(spec).endsWith('/'));
  const normalized=packagePrefix+relative+(String(spec).endsWith('/')&&relative?'/':'');
  return Object.freeze({spec:normalized,resolve(leaf){if(typeof leaf!=='string')throw Error('Invalid package relative path');const base=normalized.endsWith('/')?normalized:normalized.slice(0,normalized.lastIndexOf('/')+1);const result=base+leaf;packageRelative(result,leaf.endsWith('/'));return result;}});
}
function registerChrome(manifestURI, entries){
  if(packageRelative(manifestURI)!=='manifest.json'||!Array.isArray(entries)||entries.length>8)throw Error('Invalid own-package chrome registration');
  const validated=new Map();
  for(const entry of entries){
    if(!Array.isArray(entry)||entry.length!==3||entry[0]!=='content'||typeof entry[1]!=='string'||!/^[A-Za-z0-9._-]{1,64}$/.test(entry[1]))throw Error('Only own-package chrome content registration is supported');
    const alias=entry[1].toLowerCase();
    if(chromeAliases.has(alias)||validated.has(alias))throw Error('Duplicate chrome alias');
    // Relative targets are deliberately treated as own-package relative only.
    const target=entry[2].startsWith(packagePrefix)?entry[2]:packagePrefix+entry[2];
    validated.set(alias,packagePath(target,true).rel);
  }
  for(const [k,v] of validated)chromeAliases.set(k,v);
  let active=true;return Object.freeze({destruct(){if(active){for(const k of validated.keys())chromeAliases.delete(k);active=false;}}});
}
const addonStartup=Object.freeze({registerChrome});
const addonInterface=Object.freeze({name:'amIAddonManagerStartup'});
const ComponentsAPI=Object.freeze({
  classes:Object.freeze({'@mozilla.org/addons/addon-manager-startup;1':Object.freeze({getService(iface){if(iface!==addonInterface)throw Error('Unsupported Gecko interface');return addonStartup;}})}),
  interfaces:Object.freeze({amIAddonManagerStartup:addonInterface})
});
function packageLoadSubScript(uri,scope=null,encoding='UTF-8'){
  if(!['UTF-8','UTF8','utf-8','utf8'].includes(encoding))throw Error('Unsupported package script encoding');
  const rel=packageRelative(uri);
  if(!/\.(js|ts)$/i.test(rel))throw Error('Only own-package JavaScript/TypeScript scripts may be loaded');
  let source=new TextDecoder('utf-8',{fatal:true}).decode(packageRead(uri,8*1024*1024));
  if(rel.endsWith('.ts'))source=stripTypeScriptTypes(source,{mode:'strip'});
  let target=context;
  if(scope!==null&&scope!==undefined){
    if(typeof scope!=='object'||Array.isArray(scope)||scope===Zotero||scope===ServicesAPI||scope===ComponentsAPI)throw Error('Expected isolated plugin script scope');
    if(vm.isContext(scope))target=scope;
    else {
      Object.assign(scope,{Zotero,Services:ServicesAPI,Components:ComponentsAPI,ZoteroPane:Pane,Zotero_Tabs:Tabs,console:safeConsole,APP_STARTUP:1,APP_SHUTDOWN:2});
      target=vm.createContext(scope,{name:'lit-own-package-script',codeGeneration:{strings:false,wasm:false}});
    }
  }
  if(!target)throw Error('Plugin bootstrap context not initialized');
  return new vm.Script(source,{filename:rel}).runInContext(target,{timeout:1000});
}
const ServicesAPI=Object.freeze({
  io:Object.freeze({newURI(spec){return ownPackageUri(spec);}}),
  scriptloader:Object.freeze({loadSubScript:packageLoadSubScript})
});
function uriSpec(uri){return typeof uri==='string'?uri:uri?.spec;}
const FileAPI=Object.freeze({
  getResource(uri){return new TextDecoder('utf-8',{fatal:true}).decode(packageRead(uri));},
  getContents(uri){return FileAPI.getResource(uri);},
  pathToFile(uri){const spec=uriSpec(uri);if(typeof spec!=='string')throw Error('Invalid capability URI');if(spec.startsWith('lit-resource://')&&resources.has(spec.slice(15)))return Object.freeze({spec,path:spec});if(spec.startsWith('lit-output://')&&outputGrants.has(spec.slice(13)))return Object.freeze({spec,path:spec});return ownPackageUri(spec);},
  async getBinaryContentsAsync(uri){const spec=uriSpec(uri);if(typeof spec!=='string')throw Error('Invalid resource URI');if(spec.startsWith(packagePrefix)||spec.startsWith('chrome://'))return packageRead(spec).toString('latin1');const p=await bridge('resources.read',{uri:spec});if(p.encoding!=='hex')throw Error('Invalid resource encoding');let out='';for(let i=0;i<p.data.length;i+=2)out+=String.fromCharCode(parseInt(p.data.slice(i,i+2),16));return out;},
  async getContentsAsync(uri){const spec=uriSpec(uri);if(typeof spec==='string'&&spec.startsWith('lit-output://'))return (await bridge('outputs.read',{uri:spec})).text;const binary=await FileAPI.getBinaryContentsAsync(spec);return new TextDecoder('utf-8',{fatal:true}).decode(Uint8Array.from(binary,x=>x.charCodeAt(0)));},
  async putContentsAsync(uri,text){const spec=uriSpec(uri);if(typeof spec!=='string'||!spec.startsWith('lit-output://')||!outputGrants.has(spec.slice(13))||typeof text!=='string')throw Error('Arbitrary file writes denied; select an output proposal');return bridge('outputs.stage',{uri:spec,text});}
});
const HTTP=Object.freeze({
  async request(method,url,options={}){
    if(method!=='GET'||typeof url!=='string'||options?.body!=null||options?.headers&&Object.keys(options.headers).length||options?.responseType&&!['text','json'].includes(options.responseType))throw Error('Only pre-approved captured GET response supported; live network denied');
    const r=await bridge('http.response',{method,url});
    const allowed=Array.isArray(options?.successCodes)?options.successCodes.includes(r.status):r.status>=200&&r.status<300;
    if(!allowed)throw Error('Captured HTTP status '+r.status);
    const body=r.body;
    return Object.freeze({status:r.status,responseURL:r.url,responseText:body,response:options?.responseType==='json'?JSON.parse(body):body,getResponseHeader(name){return String(name).toLowerCase()==='content-type'?r.contentType:null;}});
  }
});
// Native citation formats only; no arbitrary translator source, file-location writes or hidden network.
const exportFormats=Object.freeze([
  {translatorID:'lit-bibtex',label:'BibTeX',format:'bibtex'},
  {translatorID:'lit-ris',label:'RIS',format:'ris'},
  {translatorID:'lit-csl-json',label:'CSL JSON',format:'csl-json'},
  {translatorID:'lit-csv',label:'CSV (Lit metadata)',format:'csv'}
].map(Object.freeze));
class ExportTranslation {
  constructor(){this.items=[];this.format=null;this.string='';this.handlers=new Map();this.location=null;}
  async getTranslators(){return exportFormats.map(x=>({...x}));}
  setItems(items){if(!Array.isArray(items)||!items.length||items.length>100||items.some(i=>!i?.isRegularItem?.()||!i.nativeID))throw Error('Export requires 1–100 saved parent items');this.items=items.map(i=>i.nativeID);}
  setTranslator(translator){const id=typeof translator==='string'?translator:translator?.translatorID;const selected=exportFormats.find(t=>t.translatorID===id);if(!selected)throw Error('Unsupported native export translator');this.format=selected.format;}
  setHandler(type,fn){if(!['done'].includes(type)||typeof fn!=='function')throw Error('Unsupported export handler');this.handlers.set(type,fn);}
  setLocation(uri){const spec=uriSpec(uri);if(typeof spec!=='string'||!spec.startsWith('lit-output://')||!outputGrants.has(spec.slice(13)))throw Error('Native export location requires explicit output proposal');this.location=spec;}
  async translate(){if(!this.format||!this.items.length)throw Error('Select native format and items first');try{this.string=(await bridge('citation.export',{ids:this.items,format:this.format})).text;if(this.location)await FileAPI.putContentsAsync(this.location,this.string);}catch(e){const fn=this.handlers.get('done');if(fn)await fn(this,false);throw e;}const fn=this.handlers.get('done');if(fn)await fn(this,true);return true;}
}
// Native CSL Quick Copy. The upstream synchronous bibliography method is
// available only for the exact explicitly granted startup snapshot. Other
// current item sets use the clearly named asynchronous extension.
const quickCopyStyles=new Map(),quickCopySnapshots=new Map();
function quickCopyValue(value){
  if(!value||typeof value.text!=='string'||typeof value.html!=='string'||
      Buffer.byteLength(JSON.stringify(value))>128*1024)throw Error('Invalid native Quick Copy output');
  return Object.freeze({text:value.text,html:value.html});
}
function quickCopyItems(items){
  if(!Array.isArray(items)||!items.length||items.length>32)throw Error('Quick Copy requires 1–32 saved items');
  const seen=new Set(),exact=[];
  for(const item of items){
    if(!(item instanceof Item)||!item.isRegularItem()||item._new||!item.nativeID||objects.get(item.nativeID)!==item||
       item._dirty.size||item._saving||!Number.isSafeInteger(item.version)||item.version<1||seen.has(item.nativeID))throw Error('Quick Copy requires distinct clean current bibliographic items');
    seen.add(item.nativeID);exact.push({id:item.nativeID,revision:item.version});
  }
  return exact;
}
function quickCopyStyle(format){
  if(typeof format!=='string'||!format.startsWith('bibliography=')||format.length>512)throw Error('Explicit bundled bibliography format required');
  const id=format.slice('bibliography='.length);
  if(!quickCopyStyles.has(id))throw Error('Unavailable or unauthorized bundled Quick Copy style');
  return id;
}
function installQuickCopy(host){
  quickCopyStyles.clear();quickCopySnapshots.clear();
  for(const s of host?.citationStyles||[]){
    if(!s||typeof s.styleID!=='string'||!/^https?:\/\/www\.zotero\.org\/styles\/(apa|ieee)$/.test(s.styleID)||typeof s.title!=='string'||!s.title||s.title.length>256||
       s.hasBibliography!==true||quickCopyStyles.has(s.styleID)||quickCopyStyles.size>=2)throw Error('Invalid host Quick Copy style catalog');
    quickCopyStyles.set(s.styleID,Object.freeze({styleID:s.styleID,title:s.title,hasBibliography:true}));
  }
  for(const row of host?.quickCopySnapshot||[]){
    if(!row||!quickCopyStyles.has(row.styleID)||quickCopySnapshots.has(row.styleID)||quickCopySnapshots.size>=2)throw Error('Invalid host Quick Copy snapshot');
    const exact=quickCopyItems(selected);
    if(JSON.stringify(row.items)!==JSON.stringify(exact))throw Error('Quick Copy snapshot differs from reviewed selection');
    quickCopySnapshots.set(row.styleID,Object.freeze({items:JSON.stringify(exact),bibliography:quickCopyValue(row.output?.bibliography),citation:quickCopyValue(row.output?.citation)}));
  }
}
const Styles=Object.freeze({
  getVisible(){if(!quickCopyStyles.size)throw Error('Citation style permission unavailable');return [...quickCopyStyles.values()].map(style=>({...style}));},
  get(styleID){if(typeof styleID!=='string')throw Error('Expected bundled style identity');const s=quickCopyStyles.get(styleID);return s?{...s}:false;}
});
const QuickCopy=Object.freeze({
  getContentFromItems(items,format,callback=null,asCitation=false){
    if(callback!==null&&callback!==undefined||typeof asCitation!=='boolean')throw Error('Only synchronous bibliography/citation mode supported; no translator callback');
    const id=quickCopyStyle(format),exact=quickCopyItems(items),snapshot=quickCopySnapshots.get(id);
    if(!snapshot||snapshot.items!==JSON.stringify(exact))throw Error('Quick Copy startup snapshot unavailable for this set; await getContentFromItemsAsync');
    const value=asCitation?snapshot.citation:snapshot.bibliography;
    return {...value};
  },
  async getContentFromItemsAsync(items,format,asCitation=false){
    if(typeof asCitation!=='boolean')throw Error('Expected citation mode flag');
    const id=quickCopyStyle(format),exact=quickCopyItems(items);
    const result=await bridge('citation.quickCopy',{items:exact,styleID:id,asCitation});
    if(JSON.stringify(quickCopyItems(items))!==JSON.stringify(exact))throw Error('Quick Copy item changed while rendering');
    return {...quickCopyValue(result)};
  }
});
const Tabs=Object.freeze({
  get selectedID(){return uiSelected;},
  getTab(id){const t=uiTabs.get(String(id));if(!t)return null;return Object.freeze({id:t.id,type:t.type,data:Object.freeze({itemID:legacy?t.item.numericId:t.item.nativeID})});}
});
const Reader=Object.freeze({
  getByTabID(id){const t=uiTabs.get(String(id));if(t?.type!=='reader')return null;return Object.freeze({tabID:t.id,itemID:legacy?t.item.numericId:t.item.nativeID,page:t.page,attachmentVersion:t.attachmentVersion,async getAnnotationsAsync(){const a=await Items.getAsync(t.item.nativeID);if(a._data.attachmentVersion!==t.attachmentVersion)throw Error('Reader attachment version changed');return a.getAnnotationsAsync();}});},
  registerEventListener(type,handler,pluginID){if(type!=='readerStateChanged'||typeof handler!=='function'||pluginID!==pluginData?.id)throw Error('Only native readerStateChanged event is supported; no DOM event injection');readerListeners.set(handler,type);},
  unregisterEventListener(type,handler){if(type==='readerStateChanged')readerListeners.delete(handler);}
});
const Notes=Object.freeze({
  getByTabID(id){const t=uiTabs.get(String(id));if(t?.type!=='note')return null;return Object.freeze({tabID:t.id,itemID:legacy?t.item.numericId:t.item.nativeID,async getNoteItem(){return Items.getAsync(t.item.nativeID);},async getNoteDocumentAsync(){return (await Items.getAsync(t.item.nativeID)).getNoteDocumentAsync();}});},
  async getDocumentAsync(id){return (await Items.getAsync(id)).getNoteDocumentAsync();},
  open(){throw Error('Opening note windows requires native UI action')},
  toggleSidebar(){throw Error('Native UI sidebar is not a Gecko DOM')}
});
async function deliverUiEvents(events){
  let count=0;
  for(const e of events){
    const t=uiTabs.get(e.tab_id);if(!t)continue;
    const reader=Reader.getByTabID(t.id);
    if(e.action==='select')uiSelected=t.id;
    if(reader)for(const fn of readerListeners.keys()){try{await fn(Object.freeze({type:'readerStateChanged',action:e.action,reader}));count++;}catch(_){}}
    const action={open:'add',select:'select',close:'close',change:'modify'}[e.action];
    if(action)count+=await notify({action,type:'tab',ids:[t.id]});
    if(e.action==='close'){uiTabs.delete(t.id);if(uiSelected===t.id)uiSelected=null;}
  }
  return count;
}
// Independently implemented bounded CSL data conversion. It is not a complete
// Zotero field/schema mapping or citeproc engine and never saves items implicitly.
const cslTypes=Object.freeze({journalArticle:'article-journal',book:'book',bookSection:'chapter',conferencePaper:'paper-conference',thesis:'thesis',report:'report',webpage:'webpage',newspaperArticle:'article-newspaper',magazineArticle:'article-magazine',preprint:'article',document:'document',dataset:'dataset',software:'software',computerProgram:'software',film:'motion_picture',videoRecording:'motion_picture',patent:'patent'});
const fromCslTypes=Object.freeze({'article-journal':'journalArticle',book:'book',chapter:'bookSection','paper-conference':'conferencePaper',thesis:'thesis',report:'report',webpage:'webpage','article-newspaper':'newspaperArticle','article-magazine':'magazineArticle',article:'preprint',document:'document',dataset:'dataset',software:'computerProgram',motion_picture:'videoRecording',patent:'patent'});
const cslFields=Object.freeze({title:'title',DOI:'DOI',URL:'url','container-title':'publicationTitle',volume:'volume',issue:'issue',page:'pages',publisher:'publisher','publisher-place':'place',ISBN:'ISBN',ISSN:'ISSN',language:'language',abstract:'abstractNote',edition:'edition','title-short':'shortTitle'});
function boundedUtilityString(value,max=8192){const s=String(value??'');if(Buffer.byteLength(s)>max)throw Error('Utility string budget exceeded');return s;}
function boundedUtilityObject(value){if(!value||typeof value!=='object'||Array.isArray(value)||Buffer.byteLength(JSON.stringify(value))>256*1024)throw Error('Utility object budget exceeded');}
function cslName(creator){const c=creatorValue(creator);return c.fieldMode===1?{literal:c.lastName}:{family:c.lastName,given:c.firstName};}
function itemToCSLJSON(item){
  if(!item||typeof item!=='object'||item.isRegularItem&&!item.isRegularItem())throw Error('Regular item required for CSL projection');
  const get=k=>typeof item.getField==='function'?item.getField(k):item[k];
  const type=Object.hasOwn(cslTypes,item.itemType)?cslTypes[item.itemType]:null;if(!type)throw Error('Unsupported CSL item type');
  const out={type};const key=get('citationKey')||item.nativeID||item.key||item.id;
  if(key!==undefined&&key!==null&&key!=='')out.id=boundedUtilityString(key,512);
  if(get('citationKey'))out['citation-key']=boundedUtilityString(get('citationKey'),128);
  for(const [c,z] of Object.entries(cslFields)){const v=get(z);if(v!==undefined&&v!==null&&v!=='')out[c]=boundedUtilityString(v,z==='abstractNote'?256*1024:8192);}
  const date=boundedUtilityString(get('date'),256);if(date){
    const match=/^(\d{4})(?:-(\d{1,2})(?:-(\d{1,2}))?)?$/.exec(date);
    if(match&&Number(match[1])>0&&(!match[2]||Number(match[2])>=1&&Number(match[2])<=12)&&(!match[3]||Number(match[3])>=1&&Number(match[3])<=31))out.issued={'date-parts':[match.slice(1).filter(Boolean).map(Number)]};
    else out.issued={literal:date};
  }
  const creators=typeof item.getCreatorsJSON==='function'?item.getCreatorsJSON():item.creators||[];
  if(!Array.isArray(creators)||creators.length>1000)throw Error('Creator conversion budget');
  for(const role of ['author','editor','translator']){const names=creators.filter(x=>creatorValue(x).creatorType===role).map(cslName);if(names.length)out[role]=names;}
  boundedUtilityObject(out);return out;
}
function itemFromCSLJSON(item,csl){
  if(!item||typeof item!=='object'||item.isRegularItem&&!item.isRegularItem())throw Error('Regular target item required');
  boundedUtilityObject(csl);const sourceType=csl.type||'document',type=Object.hasOwn(fromCslTypes,sourceType)?fromCslTypes[sourceType]:null;if(!type)throw Error('Unsupported CSL item type');
  const fields={};for(const [c,z] of Object.entries(cslFields)){if(Object.hasOwn(csl,c)){if(!['string','number'].includes(typeof csl[c]))throw Error('Invalid CSL field '+c);fields[z]=boundedUtilityString(csl[c],z==='abstractNote'?256*1024:8192);}}
  if(csl['citation-key']!==undefined){const key=boundedUtilityString(csl['citation-key'],128);if(!/^[A-Za-z0-9_.:-]+$/.test(key))throw Error('Invalid citation key');fields.citationKey=key;}
  if(csl.issued){const dt=csl.issued['date-parts']?.[0];if(dt){if(!Array.isArray(dt)||dt.length<1||dt.length>3||dt.some(x=>!Number.isInteger(x))||dt[0]<1||dt[0]>9999||dt.length>1&&(dt[1]<1||dt[1]>12)||dt.length>2&&(dt[2]<1||dt[2]>31))throw Error('Invalid CSL date');fields.date=dt.map((x,i)=>String(x).padStart(i===0?4:2,'0')).join('-');}else if(typeof csl.issued.literal==='string')fields.date=boundedUtilityString(csl.issued.literal,256);}
  let creators=[];for(const role of ['author','editor','translator']){if(csl[role]===undefined)continue;const names=csl[role];if(!Array.isArray(names)||creators.length+names.length>1000)throw Error('Creator conversion budget');for(const n of names){if(!n||typeof n!=='object')throw Error('Invalid CSL name');if(typeof n.literal==='string')creators.push({lastName:boundedUtilityString(n.literal,4096),firstName:'',fieldMode:1,creatorType:role});else creators.push({lastName:boundedUtilityString(n.family,4096),firstName:boundedUtilityString(n.given,4096),fieldMode:0,creatorType:role});}}
  // Validate the final target's complete mapped draft before changing
  // any saved/canonical worker-local object. Native Rust still checks the
  // same schema on persistence; source/custom fields are never widened.
  const canonical=typeName(type),mapped=new Map();
  for(const [k,v] of Object.entries(fields)){
    const storage=storageField(canonical,k);
    if(!storage||mapped.has(storage))throw Error('CSL field not valid for target item type '+k);
    mapped.set(storage,v);
  }
  if(creators.some(c=>!validCreator(canonical,c.creatorType)))throw Error('CSL creator role not supported for target item type');
  if(item instanceof Item){
    item._assertRegularEditable();
    if(mapped.has('url')&&item._data.urlRedacted)throw Error('Hidden native URL requires explicit native editing');
    const next={...item._data,itemType:canonical,creators};const dirty=new Set(item._dirty);dirty.add('itemType');dirty.add('creators');
    for(const [k,v] of mapped){next[k]=v;dirty.add(k);}
    item._data=next;item._dirty=dirty;
  }else{
    item.itemType=canonical;
    for(const [k,v] of Object.entries(fields)){const actual=actualField(canonical,k);item[actual?actual[0]:k]=v;}
    item.creators=creators;
  }
}
function cleanDOI(value){const s=boundedUtilityString(value).trim(),m=/(10\.\d{4,9}\/[A-Za-z0-9._;()/:+-]+)/i.exec(s);return m?m[1].replace(/[.,;]+$/,''):false;}
function cleanISBN(value){const s=boundedUtilityString(value).replace(/[^0-9Xx]/g,'').toUpperCase();if(/^\d{9}[\dX]$/.test(s)){let sum=0;for(let i=0;i<10;i++)sum+=(s[i]==='X'?10:Number(s[i]))*(10-i);return sum%11===0?s:false;}if(/^\d{13}$/.test(s)){const sum=[...s].reduce((a,c,i)=>a+Number(c)*(i%2?3:1),0);return sum%10===0?s:false;}return false;}
function randomString(length=8,alphabet='23456789ABCDEFGHJKLMNPQRSTUVWXYZ'){if(!Number.isInteger(length)||length<1||length>256||typeof alphabet!=='string'||alphabet.length<2||alphabet.length>256)throw Error('Random-string budget');let out='';for(let i=0;i<length;i++)out+=alphabet[crypto.randomInt(alphabet.length)];return out;}
const dataUtilities=Object.freeze({itemToCSLJSON,itemFromCSLJSON,cleanDOI,cleanISBN,generateObjectKey:()=>randomString(8),randomString,deepCopy(v){const raw=JSON.stringify(v);if(typeof raw!=='string'||Buffer.byteLength(raw)>256*1024)throw Error('Copy budget exceeded');return JSON.parse(raw);}});
// A narrow independently authored declarative MenuManager adapter. It accepts
// static labels (a Lit extension) or literal l10n tokens (not translated here).
// Neither callbacks nor Gecko DOM objects cross the native protocol boundary.
let menuMode=false, menuPhase='off';
const registrations=new Map(), menuCommands=new Map();
const menuId=s=>typeof s==='string'&&s.length<=96&&/^[A-Za-z0-9_@+.-]+$/.test(s)&&s!=='.'&&s!=='..'&&!s.endsWith('.');
function menuLabel(spec){
  if(typeof spec.label!=='string'&&!menuId(spec.l10nID))throw Error('Static label or localization token required');
  const label=typeof spec.label==='string'?spec.label:'['+spec.l10nID+']';
  if(!label.trim()||Buffer.byteLength(label)>256||/[\x00-\x1f\x7f<>\u202a-\u202e\u2066-\u2069]/u.test(label))throw Error('Invalid static menu label');
  return label;
}
const MenuManager=Object.freeze({
  registerMenu(spec){
    if(!menuMode||menuPhase!=='register')throw Error('Explicit native menu registration review required');
    if(!spec||spec.pluginID!==pluginData.id||!menuId(spec.menuID)||!['main/library/item','main/menubar/tools'].includes(spec.target)||!Array.isArray(spec.menus)||!spec.menus.length||spec.menus.length>8||registrations.has(spec.menuID)||registrations.size>=32)throw Error('Unsupported or duplicate declarative menu registration');
    const entries=[],callbacks=new Map();
    function walk(nodes,groups,base){
      if(!Array.isArray(nodes)||!nodes.length||nodes.length>8)throw Error('Invalid menu group');
      for(let i=0;i<nodes.length;i++){
        const n=nodes[i],id=base+'.'+i;
        if(!n||typeof n!=='object')throw Error('Invalid menu node');
        const supported=n.menuType==='submenu'?['menuType','label','l10nID','menus']:['menuType','label','l10nID','onCommand','onShowing'];
        if(Object.keys(n).some(k=>!supported.includes(k)))throw Error('Unsupported menu property');
        const label=menuLabel(n);
        if(n.menuType==='submenu'&&!groups.length){walk(n.menus,[label],id);continue;}
        if(n.menuType!=='menuitem'||typeof n.onCommand!=='function'||(n.onShowing!==undefined&&typeof n.onShowing!=='function'))throw Error('Unsupported menu node');
        // onShowing is evaluated only in the explicitly reviewed action, never during discovery or ambient item/hover access.
        entries.push({id,target:spec.target,label,groups:[...groups],visibility_hook:typeof n.onShowing==='function'});callbacks.set(id,{command:n.onCommand,show:n.onShowing});
      }
    }
    if(Object.keys(spec).some(k=>!['menuID','pluginID','target','menus'].includes(k)))throw Error('Unsupported menu registration property');
    walk(spec.menus,[],spec.menuID);
    if(menuCommands.size+callbacks.size>64||[...callbacks.keys()].some(k=>menuCommands.has(k)))throw Error('Menu registry exceeds budget or overlaps');
    // Publish atomically after all nodes have been validated.
    registrations.set(spec.menuID,entries);for(const [id,fn] of callbacks)menuCommands.set(id,fn);
    return spec.menuID;
  },
  unregisterMenu(id){
    if(!menuMode||!['register','stop'].includes(menuPhase))throw Error('Native menu registration phase required');
    const entries=registrations.get(id);if(!entries)return false;
    for(const entry of entries)menuCommands.delete(entry.id);
    registrations.delete(id);return true;
  },
});
// Read-only providers share the exact native catalog/review transaction.
// They are never executed in discovery, on scroll, or on item selection.
function registerProvider(spec,kind){
  if(!menuMode||menuPhase!=='register')throw Error('Explicit native UI registration review required');
  const column=kind==='column',key=spec?.[column?'dataKey':'rowID'];
  if(!spec||spec.pluginID!==pluginData.id||!menuId(key))throw Error('Invalid or foreign UI provider');
  const allowed=column?['dataKey','label','pluginID','dataProvider']:['rowID','label','pluginID','position','multiline','nowrap','editable','onGetData'];
  if(Object.keys(spec).some(k=>!allowed.includes(k)))throw Error('Unsupported UI provider property');
  if(!column&&((spec.position!==undefined&&spec.position!=='afterCreators')||spec.editable!==false||(spec.multiline!==undefined&&spec.multiline!==false)||(spec.nowrap!==undefined&&spec.nowrap!==false)))throw Error('Only read-only single-line native info rows supported');
  const fn=column?spec.dataProvider:spec.onGetData;
  if(typeof fn!=='function')throw Error('UI value provider required');
  const id=(column?'column.':'info.')+key;
  if(registrations.has(id)||menuCommands.has(id)||registrations.size>=32||menuCommands.size>=64)throw Error('Duplicate or oversized UI registry');
  let labelSpec=typeof spec.label==='string'?{label:spec.label}:spec.label;
  if(!labelSpec||typeof labelSpec!=='object'||Object.keys(labelSpec).some(k=>!['label','l10nID'].includes(k)))throw Error('Static provider label required');
  const entry={id,target:column?'main/library/column':'itemPane/info/row',label:menuLabel(labelSpec),groups:[],visibility_hook:false,data_key:key};
  if(!column)entry.position='afterCreators';
  registrations.set(id,[entry]);menuCommands.set(id,{provider:fn,kind});
  return id;
}
function unregisterProvider(id,kind){
  if(typeof id!=='string'||!id.startsWith(kind==='column'?'column.':'info.'))return false;
  if(menuCommands.get(id)?.kind!==kind)return false;
  return MenuManager.unregisterMenu(id);
}
const ItemTreeManager=Object.freeze({
  async registerColumn(spec){return registerProvider(spec,'column');},
  async unregisterColumn(id){return unregisterProvider(id,'column');}
});
const ItemPaneManager=Object.freeze({
  registerInfoRow(spec){return registerProvider(spec,'info_row');},
  unregisterInfoRow(id){return unregisterProvider(id,'info_row');},
  registerSection(){throw Error('Arbitrary pane sections/DOM are unsupported in native UI');}
});
function providerValue(v){
  if(v===undefined||v===null)return null;
  if(typeof v==='boolean'||typeof v==='number'&&Number.isFinite(v))return v;
  if(typeof v==='string'&&Buffer.byteLength(v)<=512&&!/[\x00-\x1f\x7f-\x9f\u202a-\u202e\u2066-\u2069]/u.test(v))return v;
  throw Error('Provider value must be bounded plain scalar');
}
function menuSnapshot(){
  const entries=[...registrations.values()].flat().sort((a,b)=>a.id<b.id?-1:a.id>b.id?1:0);
  if(Buffer.byteLength(JSON.stringify(entries))>60*1024)throw Error('Menu descriptor byte budget');
  return entries;
}
async function invokeMenu(params){
  if(!menuMode||menuPhase!=='ready'||typeof params.entryId!=='string'||!menuCommands.has(params.entryId))throw Error('Unreviewed native menu command');
  menuPhase='invoke';const callback=menuCommands.get(params.entryId);
  const entry=menuSnapshot().find(e=>e.id===params.entryId);
  const items=Object.freeze([...selected]);
  if(callback.kind){
    if(!items.length||items.length>100)throw Error('Explicit bounded provider selection required');
    const values=[];
    for(const item of items){
      const value=callback.kind==='column'?await callback.provider(item,entry.data_key):await callback.provider(Object.freeze({rowID:entry.data_key,item,tabType:'library',editable:false}));
      values.push(providerValue(value));
    }
    if(Buffer.byteLength(JSON.stringify(values))>64*1024)throw Error('Provider result byte budget');
    menuPhase='invoked';return values;
  }
  let visible=true,enabled=true;
  if(typeof callback.show==='function'){
    await callback.show(Object.freeze({type:'popupshowing'}),Object.freeze({items,target:entry.target,setVisible(v){if(typeof v!=='boolean')throw Error('Boolean visibility required');visible=v;},setEnabled(v){if(typeof v!=='boolean')throw Error('Boolean enabled required');enabled=v;}}));
  }
  if(!visible||!enabled)throw Error('Menu command unavailable for reviewed selection');
  const value=await callback.command(Object.freeze({type:'command'}),Object.freeze({items,target:entry.target}));
  menuPhase='invoked';
  if(value===undefined||value===null)return null;
  if(typeof value==='boolean'||typeof value==='number'&&Number.isFinite(value))return value;
  if(typeof value==='string'&&Buffer.byteLength(value)<=4096)return value;
  throw Error('Menu result must be a bounded scalar');
}
// Local opaque identity, not a web link or Zotero account identifier.
const localUuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
function parseItemURI(raw){
  if(typeof raw!=='string'||raw.length>128||!raw.startsWith('lit://items/'))return null;
  const parts=raw.slice('lit://items/'.length).split('/'),unit=parts[0];
  if(!localUuid.test(unit))return null;
  if(parts.length===1)return {unit,id:unit,kind:'item',seed:'item:'+unit};
  const [,kind,id]=parts;
  if(parts.length!==3||!['note','attachment','annotation'].includes(kind)||!localUuid.test(id)||id===unit)return null;
  return {unit,id,kind,seed:kind+':'+unit+':'+id};
}
function uriFromDto(dto){
  if(!dto||typeof dto.nativeID!=='string'||!localUuid.test(dto.nativeID)||dto.id!==dto.nativeID||dto.libraryID!==1)return false;
  const kind=dto.kind,id=dto.nativeID;
  if(kind==='item')return 'lit://items/'+id;
  const unit=kind==='annotation'?dto.unitNativeID:dto.parentNativeID;
  if(!['note','attachment','annotation'].includes(kind)||typeof unit!=='string'||!localUuid.test(unit)||unit===id)return false;
  return 'lit://items/'+unit+'/'+kind+'/'+id;
}
const invalidatedURI=new Set();
function canonicalUriShape(item){
  if(!(item instanceof Item)||item._new||objects.get(item.nativeID)!==item||aliases.get(item.nativeID)!==item||
    aliases.get(item.key)!==item||aliases.get(String(item.numericId))!==item)return false;
  const uri=uriFromDto(item._data),parsed=parseItemURI(uri);
  return parsed&&item.key===deterministicKey(parsed.seed)&&item.numericId===numericAlias(parsed.seed)?uri:false;
}
function canonicalUriItem(item){
  const raw=canonicalUriShape(item);
  if(!raw||invalidatedURI.has(raw)||item._dirty.size||item._saving||!Number.isSafeInteger(item.version)||item.version<1)return false;
  const parsed=parseItemURI(raw),parent=parsed.kind==='item'?null:objects.get(parsed.unit);
  if(parent&&parent.version>item.version)return false;
  return raw;
}
function uriCached(raw){
  const parsed=parseItemURI(raw);
  if(!parsed)return false;
  const item=objects.get(parsed.id);
  return item&&canonicalUriItem(item)===raw?item:false;
}
const URI=Object.freeze({
  getItemURI(item){const uri=canonicalUriItem(item);if(!uri)throw Error('URI requires a clean saved canonical item');return uri;},
  getURIItemID(raw){const item=uriCached(raw);return item?item.id:false;},
  getURIItemLibraryKey(raw){const item=uriCached(raw);return item?{libraryID:1,key:item.key,objectType:'item'}:false;},
  async getURIItem(raw){
    const parsed=parseItemURI(raw);
    if(!parsed)return false;
    const before=objects.get(parsed.id);
    if(before){
      const shape=canonicalUriShape(before);
      if(!shape||shape!==raw)return false;
      if(before._dirty.size||before._saving)throw Error('URI item has pending changes');
    }
    const row=await bridge('items.uri',{uri:raw});
    if(row===null){if(before)invalidatedURI.add(raw);return false;}
    if(uriFromDto(row)!==raw||row.key!==deterministicKey(parsed.seed)||row.numericId!==numericAlias(parsed.seed)||
       !Number.isSafeInteger(row.revision)||row.revision<1||Buffer.byteLength(JSON.stringify(row))>512*1024)throw Error('Invalid native URI item');
    const existing=objects.get(parsed.id),alias=aliases.get(row.key),numeric=aliases.get(String(row.numericId));
    if((before&&before!==existing)||(existing&&(canonicalUriShape(existing)!==raw||existing._dirty.size||existing._saving||existing.version>row.revision))||
       (alias!==undefined&&alias!==existing)||(numeric!==undefined&&numeric!==existing))throw Error('URI item changed or has pending local changes');
    const item=materialize(row);invalidatedURI.delete(raw);return item;
  }
});
const Zotero=Object.freeze({
  version:'lit-compat-api-1',MenuManager,ItemTreeManager,ItemPaneManager,Item,Items,Collections,Tags,Search,CreatorTypes,ItemTypes,ItemFields,File:FileAPI,HTTP,Prefs,Reader,Notes,Styles,QuickCopy,Schema:Object.freeze({schemaUpdatePromise:Promise.resolve()}),initializationPromise:Promise.resolve(),Translate:Object.freeze({Export:ExportTranslation}),
  Utilities:Object.freeze({...dataUtilities,trim:s=>boundedUtilityString(s,256*1024).trim(),trimInternal:s=>String(s).replace(/\s+/g,' ').trim(),removeDiacritics:s=>String(s).normalize('NFD').replace(/[\u0300-\u036f]/g,''),cleanAuthor(name,role='author',comma=false){let firstName='',lastName=String(name).trim();if(comma&&lastName.includes(',')){[lastName,firstName]=lastName.split(',',2).map(s=>s.trim());}else if(lastName.includes(' ')){const words=lastName.split(/\s+/);lastName=words.pop();firstName=words.join(' ');}return{firstName,lastName,creatorType:role};}}),
  Promise:Object.freeze({delay(ms){if(!Number.isFinite(ms)||ms<0||ms>5000)throw Error('Delay exceeds bounded runtime');return new Promise(resolve=>setTimeout(resolve,ms));}}),
  DB:Object.freeze({queryAsync(){throw Error('Arbitrary SQL denied; use typed Item APIs');},executeTransaction(){throw Error('Multi-item arbitrary transaction not supported; use Item.saveTx');}}),
  Libraries:Object.freeze({userLibraryID:1,get(id){checkLibrary(id);return Object.freeze({id:1,name:'Local library',libraryType:'user'});},getAll(){return [Object.freeze({id:1,name:'Local library',libraryType:'user'})];}}),
  URI,
  Notifier:Object.freeze({Queue:NotifierQueue,commit:commitNotifier,reset:resetNotifier,trigger(){throw Error('Synthetic notifier events unavailable; use acknowledged native writes');},registerObserver(observer,types){const valid=['item','note','attachment','annotation','collection','tag','tab'];if(typeof observer?.notify!=='function'||!Array.isArray(types)||!types.length||types.length>valid.length||types.some(t=>!valid.includes(t))||observers.size>=256)throw Error('Invalid observer or observer budget');const id=++nextObserver;observers.set(id,{observer,types:[...new Set(types)]});return id;},unregisterObserver(id){observers.delete(id);}}),
  getActiveZoteroPane(){return Pane;},getMainWindow(){throw Error('Native GPUI main window has no Gecko DOM')},debug(){},logError(){},
});
const safeConsole=Object.freeze({log(){},warn(){},error(){},info(){}});
function loadScript(entry,params,globals){
  let source=fs.readFileSync(entry,'utf8');
  if(path.extname(entry)==='.ts'){if(typeof stripTypeScriptTypes!=='function')throw Error('Node 22.13+ TypeScript strip support required');source=stripTypeScriptTypes(source,{mode:'strip'});}
  context=vm.createContext({...globals,console:safeConsole,APP_STARTUP:1,APP_SHUTDOWN:2,ADDON_ENABLE:3,ADDON_DISABLE:4,ADDON_INSTALL:5,ADDON_UNINSTALL:6},{name:'lit-compat-bootstrap',codeGeneration:{strings:false,wasm:false}});
  new vm.Script(source,{filename:params.manifest.entry}).runInContext(context,{timeout:1000});
}
function lifecycle(name){return vm.runInContext(`typeof ${name} === "function" ? ${name} : undefined`,context,{timeout:1000});}
async function translatorStart(entry,params){
  translatorMode=true;const supplied=params.translatorInput;
  const kind=supplied.kind, textInput=String(supplied.text||'');let cursor=0,drafts=[],warnings=[];
  const selection=new Set(supplied.selected_ids||[]);
  const read=n=>{if(cursor>=textInput.length)return false;if(Number.isInteger(n)&&n>0){let part='',bytes=0;while(cursor<textInput.length){const ch=String.fromCodePoint(textInput.codePointAt(cursor));const size=Buffer.byteLength(ch);if(bytes+size>n&&part.length)break;part+=ch;cursor+=ch.length;bytes+=size;if(bytes>=n)break;}return part;}let end=textInput.indexOf('\n',cursor);if(end<0)end=textInput.length;const line=textInput.slice(cursor,end).replace(/\r$/,'');cursor=end+1;return line;};
  const url=String(supplied.url||'');
  function node(data){const attrs=data?.attributes||{},selectors=data?.selectors||{};return Object.freeze({textContent:String(data?.text||''),innerText:String(data?.text||''),getAttribute(name){return Object.hasOwn(attrs,name)?String(attrs[name]):null},href:data?.href||attrs.href||'',src:data?.src||attrs.src||'',content:attrs.content||'',querySelectorAll(selector){if(!Object.hasOwn(selectors,selector))throw Error('Selector not supplied in offline element: '+selector);return selectors[selector].map(node);},querySelector(selector){return this.querySelectorAll(selector)[0]||null;}});}
  const approvedDocuments=new WeakMap();
  function offlineDoc(projection,documentUrl){
    let location={href:documentUrl,pathname:'',search:'',hash:''};
    try{const u=new URL(documentUrl);if(!['http:','https:'].includes(u.protocol))throw Error('unsupported URL');location={href:u.href,pathname:u.pathname,search:u.search,hash:u.hash,host:u.host,hostname:u.hostname,protocol:u.protocol,origin:u.origin};}catch(_){}
    const doc=Object.freeze({title:String(projection.title||''),location:Object.freeze(location),body:node({text:projection.text||''}),querySelectorAll(selector){if(!Object.hasOwn(projection.selectors||{},selector))throw Error('Selector not supplied in offline document: '+selector);return projection.selectors[selector].map(node);},querySelector(selector){return this.querySelectorAll(selector)[0]||null;}});
    approvedDocuments.set(doc,documentUrl);
    return doc;
  }
  const doc=offlineDoc(supplied.document||{},url);
  const text=(parent,selector,index=0)=>String(parent.querySelectorAll(selector)[index]?.textContent||'').trim();
  const attr=(parent,selector,name,index=0)=>String(parent.querySelectorAll(selector)[index]?.getAttribute(name)||'');
  const deny=()=>Promise.reject(Error('Network or nested translator access denied in offline preview'));
  const responses=supplied.responses||{};
  const credentialKeys=new Set(['access_token','refresh_token','id_token','token','sessionid','session_id','session','sid','auth','authorization','password','secret','api_key','api-key','apikey','signature','sig','oauth_verifier','oauth_token','csrf-token','csrf_token','xsrf-token','xsrf_token','auth-token','key']);
  const credentialName=name=>{let k=name.toLowerCase().replace(/^data-/,'');return credentialKeys.has(k)||k.startsWith('x-amz-')||k.startsWith('x-goog-');};
  function exactResponseUrl(raw){
    if(typeof raw!=='string'||raw.length>8192)throw Error('Invalid offline response URL');
    let u;try{u=new URL(raw);}catch(_){throw Error('Invalid offline response URL');}
    if(u.protocol!=='https:'||!u.hostname||u.username||u.password||u.hash||u.href!==raw||[...u.searchParams.keys()].some(k=>credentialName(k)))throw Error('Only exact canonical credential-free HTTPS response URLs are allowed');
    return raw;
  }
  if(!responses||typeof responses!=='object'||Array.isArray(responses)||Object.keys(responses).length>32)throw Error('Offline response map exceeds budget');
  for(const [key,r] of Object.entries(responses)){
    exactResponseUrl(key);
    if(!r||typeof r!=='object'||!Number.isInteger(r.status)||r.status<200||r.status>599||typeof r.content_type!=='string'||r.content_type.length>256||/[^\x20-\x7e]/.test(r.content_type)||typeof r.body!=='string'||Buffer.byteLength(r.body)>900*1024)throw Error('Invalid offline response snapshot');
    if(r.document!==undefined&&r.document!==null&&(typeof r.document!=='object'||Array.isArray(r.document)))throw Error('Invalid offline document response projection');
  }
  function capturedResponse(raw,options={}){
    const key=exactResponseUrl(raw);
    if(options==null)options={};
    if(typeof options!=='object'||Array.isArray(options)||options.method&&options.method!=='GET'||options.body!=null||options.headers&&Object.keys(options.headers).length||options.cookieSandbox||options.user||options.password)throw Error('Only captured offline GET is available; no headers/body/credentials');
    if(!Object.hasOwn(responses,key))throw Error('Network access denied: no exact approved offline response');
    const r=responses[key];
    const allowed=Array.isArray(options.successCodes)?options.successCodes.includes(r.status):r.status>=200&&r.status<300;
    if(!allowed)throw Error('Captured HTTP status '+r.status);
    return r;
  }
  const requestText=async (raw,options={})=>capturedResponse(raw,options).body;
  const requestJSON=async (raw,options={})=>JSON.parse(capturedResponse(raw,options).body);
  const requestDocument=async (raw,options={})=>{const r=capturedResponse(raw,options);if(!r.document)throw Error('No explicit document selector projection for response');return offlineDoc(r.document,raw);};
  const request=async(method,raw,options={})=>{
    if(method!=='GET')throw Error('Only captured GET response is supported');
    const r=capturedResponse(raw,options);
    let value=r.body;
    if(options.responseType==='json')value=JSON.parse(r.body);
    else if(options.responseType==='document'){if(!r.document)throw Error('No approved document projection');value=offlineDoc(r.document,raw);}
    else if(options.responseType&&!['text'].includes(options.responseType))throw Error('Unsupported offline response type');
    return Object.freeze({status:r.status,responseURL:raw,responseText:r.body,response:value,getResponseHeader(name){return String(name).toLowerCase()==='content-type'?r.content_type:null;}});
  };
  const doGet=async(raw,callback,headers={})=>{
    if(typeof callback!=='function')throw Error('Offline doGet requires callback');
    const urls=Array.isArray(raw)?raw:[raw];if(!urls.length||urls.length>8)throw Error('Offline doGet URL budget');
    for(const u of urls){const r=await request('GET',u,{headers});await callback(r.responseText,r,u);}
  };
  const processDocuments=async(raw,processor,done)=>{
    if(typeof processor!=='function')throw Error('Offline processDocuments requires callback');
    const urls=Array.isArray(raw)?raw:[raw];if(!urls.length||urls.length>8)throw Error('Offline processDocuments URL budget');
    for(const u of urls)await processor(await requestDocument(u),u);
    if(typeof done==='function')await done();
  };
  const trim=s=>{s=String(s);if(Buffer.byteLength(s)>256*1024)throw Error('Translator text utility budget');return s.trim();};
  // Deliberately approximate, language-agnostic title case: no claim of
  // Zotero's linguistic capitalization rules/stops/acronym heuristics.
  const capitalizeTitle=(s,force=false)=>{s=trim(s);if(!force&&s!==s.toUpperCase())return s;return s.toLowerCase().replace(/(^|[^\p{L}\p{N}])\p{L}/gu,m=>m.toUpperCase());};
  class TranslatorItem{
    constructor(itemType){this.itemType=String(itemType);this.title='';this.creators=[];this.tags=[];this.notes=[];this.attachments=[];this.seeAlso=[];}
    complete(){
      if(drafts.length>=100)throw Error('Translator draft budget exceeded');if(!String(this.title||'').trim())throw Error('Translator item title required');
      const fields={};for(const k of Object.keys(this)){if(FIELDS.has(k)&&k!=='title'&&k!=='itemType'&&this[k]!==null&&this[k]!==undefined){if(!['string','number','boolean'].includes(typeof this[k]))throw Error('Invalid translator field '+k);fields[k]=String(this[k]);}}
      const creators=this.creators.map(v=>{const c=creatorValue(v);return{given:c.firstName,family:c.lastName,literal:c.fieldMode===1,role:c.creatorType};});
      const tags=this.tags.map(v=>{const t=tagValue(v);return{name:t.tag,automatic:t.type===1};});
      const notes=this.notes.map(v=>typeof v==='string'?v:String(v.note||''));
      const attachments=this.attachments.map(a=>{
        const out={title:String(a.title||'Attachment'),snapshot:a.snapshot!==false};
        const mime=a.mimeType||a.contentType;if(mime)out.mime_type=String(mime);
        if(a.url){if(!/^https?:\/\//i.test(String(a.url)))throw Error('Non-HTTP(S) attachment URL denied');out.url=String(a.url);}
        if(a.path){const match=String(a.path).match(/^lit-resource:\/\/([A-Za-z0-9_.@+-]{1,128})$/);if(!match)throw Error('Arbitrary translator attachment path denied');out.resource_id=match[1];}
        if(a.resource_id)out.resource_id=String(a.resource_id);
        if(a.document){if(!approvedDocuments.has(a.document))throw Error('Unapproved document attachment');const approvedUrl=approvedDocuments.get(a.document);if(!out.url&&approvedUrl)out.url=approvedUrl;warnings.push('Snapshot body requires an explicitly authorized native capture resource.');}
        if(!out.url&&!out.resource_id)throw Error('Attachment lacks an approved resource or URL proposal');
        return out;
      });
      drafts.push({title:String(this.title),item_type:this.itemType,fields,creators,tags,notes,attachments,relations:this.seeAlso.map(String)});
    }
  }
  const translatorHTTP=Object.freeze({request,doGet,doPost:deny});
  const utils=Object.freeze({
    ...dataUtilities,trim,capitalizeTitle,requestText,requestJSON,requestDocument,processDocuments,HTTP:translatorHTTP,
    trimInternal:s=>String(s).replace(/\s+/g,' ').trim(),
    cleanAuthor(name,role='author',comma=false){name=String(name).trim();let firstName='',lastName=name;if(comma&&name.includes(',')){[lastName,firstName]=name.split(',',2).map(s=>s.trim());}else if(name.includes(' ')){const words=name.split(/\s+/);lastName=words.pop();firstName=words.join(' ');}return{firstName,lastName,creatorType:role};},
    text,attr,removeDiacritics:s=>String(s).normalize('NFD').replace(/[\u0300-\u036f]/g,''),
  });
  const tz=Object.freeze({Item:TranslatorItem,read,debug(){},Utilities:utils,selectItems(items,cb){const chosen={};for(const k of Object.keys(items||{}))if(selection.has(k))chosen[k]=items[k];const selected=Object.keys(chosen).length?chosen:false;if(typeof cb==='function')return cb(selected);return Promise.resolve(selected);},loadTranslator(){throw Error('Nested translators not enabled in offline preview');},HTTP:translatorHTTP});
  loadScript(entry,params,{Zotero:tz,Z:tz,ZU:utils,text,attr,innerText:text,request,requestText,requestJSON,requestDocument});
  const detection=lifecycle(kind==='web'?'detectWeb':'detectImport');
  const action=lifecycle(kind==='web'?'doWeb':'doImport');
  if(typeof detection!=='function'||typeof action!=='function')throw Error('Translator requires matching detect/do functions');
  const raw=kind==='web'?await detection(doc,url):await detection();
  cursor=0;
  const detected=raw?(typeof raw==='string'?raw:kind==='import'?'import':null):null;
  if(!detected)return{detected:null,items:[],warnings:[]};
  if(supplied.detect_only===true)return{detected,items:[],warnings:[]};
  if(detected==='multiple'&&!selection.size)return{detected,items:[],warnings:['Select explicit item IDs before running a multiple-item translator.']};
  if(kind==='web')await action(doc,url);else await action();
  return{detected,items:drafts,warnings};
}
async function start(params){
  if(context)throw Error('Already started');if(params.apiVersion!==1)throw Error('Host version mismatch');
  const root=path.resolve(params.root),entry=path.resolve(root,params.manifest.entry);
  if(!entry.startsWith(root+path.sep))throw Error('Entry path escape');
  if(params.translatorInput)return translatorStart(entry,params);
  menuMode=params.menuMode===true;menuPhase=menuMode?'register':'off';
  for(const t of params.hostContext?.uiTabs||[])uiTabs.set(t.id,t);uiSelected=params.hostContext?.uiSelectedTab||null;
  packageRoot=fs.realpathSync(root);packagePrefix='lit-plugin://'+encodeURIComponent(params.manifest.id)+'/';packageLoads=0;packageBytes=0;outputGrants=new Map((params.hostContext?.outputs||[]).map(g=>[g.id,g]));chromeAliases.clear();
  legacy=params.manifest.compatibility==='zotero-bootstrap-subset-v1';
  lifecycleKind=params.lifecycle?.kind||'startup';
  for(const col of params.hostContext?.collections||[])cacheCollection(col);
  selected=(params.hostContext?.selection||[]).map(materialize);
  installQuickCopy(params.hostContext);
  for(const c of params.hostContext?.childNotes||[])materialize(c);
  selectedCollection=params.hostContext?.selectedCollection||null;
  installCollectionItems(params.hostContext);
  resources=new Map((params.hostContext?.resources||[]).map(r=>[r.id,r]));
  privatePrefs=Object.create(null);prefDefaults=Object.create(null);
  for(const [key,val] of Object.entries(params.hostContext?.privatePrefs||{}))privatePrefs[prefKey(key)]=prefValue(val);
  const prefsScript=path.join(root,'prefs.js');
  if(fs.existsSync(prefsScript)){
    const define=(key,value)=>{key=prefKey(key);if(!Object.hasOwn(prefDefaults,key)&&Object.keys(prefDefaults).length>=256)throw Error('Plugin preference defaults exceed budget');prefDefaults[key]=prefValue(value);};
    const defaultsContext=vm.createContext({pref:define},{name:'lit-private-pref-defaults',codeGeneration:{strings:false,wasm:false}});
    new vm.Script(fs.readFileSync(prefsScript,'utf8'),{filename:'prefs.js'}).runInContext(defaultsContext,{timeout:1000});
  }

  pluginData=Object.freeze({id:params.manifest.id,version:params.manifest.version,rootURI:packagePrefix,resourceURI:ownPackageUri(packagePrefix),outputGrants:Object.freeze([...outputGrants.values()].map(g=>Object.freeze({...g})))});
  loadScript(entry,params,{Zotero,ZoteroPane:Pane,Zotero_Tabs:Tabs,Services:ServicesAPI,Components:ComponentsAPI});
  if(lifecycleKind==='install_hook'||lifecycleKind==='uninstall_hook'){
    const fn=lifecycle(lifecycleKind==='install_hook'?'install':'uninstall');if(typeof fn==='function')return(await fn(pluginData,lifecycleKind==='install_hook'?5:6))??null;return null;
  }
  const startup=lifecycle('startup');if(typeof startup!=='function')throw Error('Compatible bootstrap requires startup(data, reason)');
  const result=(await startup(pluginData,3))??null;
  if(menuMode){menuPhase='ready';return{menuEntries:menuSnapshot()};}
  const uiNotified=await deliverUiEvents(params.hostContext?.uiEvents||[]);
  if(lifecycleKind==='notification'){
    const event=params.nativeNotification;if(!event||!Array.isArray(event.ids)||!event.ids.length||!Array.isArray(event.numericIds)||event.numericIds.length!==event.ids.length)throw Error('Native scoped notification projection required');const count=await notify(event);
    return {startup:result,notified:count};
  }
  if((params.hostContext?.uiEvents||[]).length)return{startup:result,uiNotified};
  return result;
}
async function stop(){
  if(!context)return null;
  if(menuMode)menuPhase='stop';
  if(!translatorMode&&['startup','notification'].includes(lifecycleKind)){const fn=lifecycle('shutdown');if(typeof fn==='function')await fn(pluginData,4);}
  const saved={privatePrefs:{...privatePrefs}};registrations.clear();menuCommands.clear();menuPhase='off';observers.clear();prefObservers.clear();context=null;objects.clear();aliases.clear();collections.clear();canonicalCollections.clear();collectionsHydrated=null;collectionItemsSnapshot=null;resources.clear();uiTabs.clear();readerListeners.clear();uiSelected=null;outputGrants.clear();chromeAliases.clear();packageRoot=null;packagePrefix=null;return saved;
}
input.on('line',async line=>{let msg;try{if(Buffer.byteLength(line)>1024*1024)throw Error('RPC line too large');msg=JSON.parse(line);if(msg.jsonrpc!=='2.0')throw Error('JSON-RPC required');if(msg.method==='host.start'||msg.method==='host.stop'||msg.method==='host.menu.invoke'){const result=msg.method==='host.start'?await start(msg.params):msg.method==='host.menu.invoke'?await invokeMenu(msg.params):await stop();send({jsonrpc:'2.0',id:msg.id,result});}else if(pending.has(msg.id)){const p=pending.get(msg.id);pending.delete(msg.id);if(msg.error)p.reject(Error(String(msg.error.message)));else p.resolve(msg.result);}else throw Error('Unexpected host message');}catch(err){if(msg&&msg.id!==undefined)send({jsonrpc:'2.0',id:msg.id,error:{code:-32000,message:String(err.message).slice(0,2000)}});else process.exitCode=1;}});
input.on('close',()=>process.exit(0));
