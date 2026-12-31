// Wire extension for host-reviewed requests, included in existing journal
// after Wire/Delta definitions. No additional authority or independent log.
// In this research fixture only strict, typed, already-reviewed submissions.
struct HostDependency {
    std::vector<Path> selected;
    std::string compatibility_before,compatibility_after,root_before,root_after;
    bool operator==(const HostDependency&)const=default;
};
struct HostReversal {
    std::string original_request,direction;
    U64 original_operation{};
    bool operator==(const HostReversal&)const=default;
};
struct HostViewWitness {
    std::string view_id,base_digest,compatibility,dependency_root,sealed_effect;
    std::vector<Path> selected;
    bool operator==(const HostViewWitness&)const=default;
};
struct HostRequest {
    std::string request_id,request_digest,review_id,review_digest;
    std::string workspace,subject_kind,subject,actor,task,session,lease;
    U64 project_revision{},policy_revision{},writer_epoch{},base{};
    bool checkpoint{};
    std::optional<HostDependency> dependency;
    std::optional<HostReversal> reversal;
    std::optional<HostViewWitness> view;
    std::optional<NoEffectWitness> no_effect;
    bool operator==(const HostRequest&)const=default;
};
bool host_id(std::string_view s){return s.size()==32&&std::all_of(s.begin(),s.end(),[](char c){return (c>='0'&&c<='9')||(c>='a'&&c<='f');})&&std::any_of(s.begin(),s.end(),[](char c){return c!='0';});}
void validate_host(const HostRequest& h,bool complete=true){
    require(host_id(h.request_id)&&hash_shape(h.request_digest)&&host_id(h.review_id)&&(!complete||hash_shape(h.review_digest))&&
        host_id(h.workspace)&&(h.subject_kind=="study"||h.subject_kind=="chat")&&host_id(h.subject)&&host_id(h.actor)&&
        (h.task.empty()||host_id(h.task))&&host_id(h.session)&&host_id(h.lease)&&h.writer_epoch>0,"invalid host request metadata");
    if(h.reversal){const auto& r=*h.reversal;require(!h.checkpoint&&host_id(r.original_request)&&r.original_request!=h.request_id&&r.original_operation>0&&
        (r.direction=="undo"||r.direction=="redo"),"invalid host reversal identity");}
    if(h.view){const auto& v=*h.view;require(!h.reversal&&host_id(v.view_id)&&hash_shape(v.base_digest)&&hash_shape(v.compatibility)&&hash_shape(v.dependency_root)&&hash_shape(v.sealed_effect)&&!v.selected.empty()&&v.selected.size()<=256,"invalid sealed view witness");
        Path previous;for(const auto& p:v.selected){static_cast<void>(components(p));require(previous.empty()||previous<p,"view selection not unique/sorted");previous=p;}
        if(h.dependency)require(h.dependency->selected==v.selected&&h.dependency->compatibility_before==v.compatibility&&h.dependency->root_before==v.dependency_root,"view dependency origin mismatch");}
    if(h.no_effect){const auto& n=*h.no_effect;static_cast<void>(components(n.path));
        require(h.checkpoint&&!h.reversal&&!h.view&&!h.dependency&&n.before.live&&hash_shape(n.sha256)&&n.before.revision<=h.base&&
            (n.before.version?*n.before.version>0:n.before.revision==0),"invalid direct no-effect witness");}
    if(h.dependency){const auto& d=*h.dependency;require(!h.checkpoint&&!d.selected.empty()&&d.selected.size()<=256&&
        hash_shape(d.compatibility_before)&&hash_shape(d.compatibility_after)&&(!complete||(hash_shape(d.root_before)&&hash_shape(d.root_after)&&d.root_before!=d.root_after)),"invalid dependency transition");
        Path previous;for(const auto& p:d.selected){static_cast<void>(components(p));require(previous.empty()||previous<p,"dependency selection not unique/sorted");previous=p;}}
}
void put_host(Wire& w,const HostRequest& h){
    w.str(h.request_id);w.str(h.request_digest);w.str(h.review_id);w.str(h.review_digest);
    w.str(h.workspace);w.str(h.subject_kind);w.str(h.subject);w.str(h.actor);w.str(h.task);w.str(h.session);w.str(h.lease);
    w.put(h.project_revision);w.put(h.policy_revision);w.put(h.writer_epoch);w.put(h.base);w.put(h.checkpoint?1:0);w.put(h.dependency?1:0);
    if(h.dependency){const auto& d=*h.dependency;w.str(d.compatibility_before);w.str(d.compatibility_after);w.str(d.root_before);w.str(d.root_after);
        w.put(d.selected.size());for(const auto& p:d.selected)w.str(p);}
    // Preserve exact old schema-1/2/3 bytes and digest. Schema 4 explicitly
    // records the direct typed no-effect before proof, not a new version.
    if(h.reversal){w.put(2);w.str(h.reversal->original_request);w.put(h.reversal->original_operation);w.str(h.reversal->direction);}
    if(h.view){const auto& v=*h.view;w.put(3);w.str(v.view_id);w.str(v.base_digest);w.str(v.compatibility);w.str(v.dependency_root);w.str(v.sealed_effect);w.put(v.selected.size());for(const auto& p:v.selected)w.str(p);}
    if(h.no_effect){const auto& n=*h.no_effect;w.put(4);w.str(n.path);w.put(n.before.version.value_or(0));put_optional_stamp(w,n.before.live);w.put(n.before.revision);w.str(n.sha256);}
}
HostRequest get_host(Wire& w,U64 schema=1,bool descriptor=false){
    HostRequest h;h.request_id=w.str();h.request_digest=w.str();h.review_id=w.str();h.review_digest=w.str();
    h.workspace=w.str();h.subject_kind=w.str();h.subject=w.str();h.actor=w.str();h.task=w.str();h.session=w.str();h.lease=w.str();
    h.project_revision=w.get();h.policy_revision=w.get();h.writer_epoch=w.get();h.base=w.get();auto checkpoint=w.get(),dependency=w.get();
    require(checkpoint<=1&&dependency<=1,"invalid host flags");h.checkpoint=checkpoint!=0;
    if(dependency){HostDependency d;d.compatibility_before=w.str();d.compatibility_after=w.str();d.root_before=w.str();d.root_after=w.str();
        auto count=w.get();require(count>0&&count<=256,"host dependency count bound");for(U64 i=0;i<count;++i)d.selected.push_back(w.path());h.dependency=std::move(d);}
    if(schema>1||(descriptor&&w.cursor<w.bytes.size())){
        auto extension=w.get();require((descriptor||extension==schema)&&(extension==2||extension==3||extension==4),"invalid host extension");
        if(extension==2){HostReversal r;r.original_request=w.str();r.original_operation=w.get();r.direction=w.str();h.reversal=std::move(r);}
        else if(extension==3){HostViewWitness v;v.view_id=w.str();v.base_digest=w.str();v.compatibility=w.str();v.dependency_root=w.str();v.sealed_effect=w.str();auto count=w.get();require(count>0&&count<=256,"view selection bound");for(U64 i=0;i<count;++i)v.selected.push_back(w.path());h.view=std::move(v);}
        else{NoEffectWitness n;n.path=w.path();auto id=w.get();if(id)n.before.version=id;n.before.live=get_optional_stamp(w);n.before.revision=w.get();n.sha256=w.str();h.no_effect=std::move(n);}
    }
    validate_host(h);return h;
}
constexpr U64 HOST_ENVELOPE_RECORD=11;
Wire with_host(Wire&& inner,const std::optional<HostRequest>& h){
    if(!h)return std::move(inner);
    validate_host(*h);Wire outer;outer.put(HOST_ENVELOPE_RECORD);outer.put(h->no_effect?4:h->view?3:h->reversal?2:1);put_host(outer,*h);outer.put(inner.bytes.size());
    require(inner.bytes.size()<=JOURNAL_FRAME_LIMIT&&outer.bytes.size()<=JOURNAL_FRAME_LIMIT-inner.bytes.size(),"host journal frame bound");outer.bytes+=inner.bytes;return outer;
}
std::optional<HostRequest> unwrap_host(Wire& wire){
    auto record=wire.get();if(record!=HOST_ENVELOPE_RECORD){wire.cursor=0;return {};}
    auto schema=wire.get();require(schema==1||schema==2||schema==3||schema==4,"unsupported host envelope schema");auto host=get_host(wire,schema);auto len=wire.get();
    require(len>0&&len<=JOURNAL_FRAME_LIMIT&&wire.bytes.size()-wire.cursor==len,"torn host envelope");
    auto bytes=wire.bytes.substr(wire.cursor);wire=Wire{std::move(bytes)};auto inner=wire.get();wire.cursor=0;
    // Version 1 permits only exact ordinary typed prepared/terminal/event.
    // Existing numeric frame tags are stable; no recursive envelopes.
    require(inner==2||inner==10||inner==3||inner==9||inner==5,"unsupported host inner record");
    require((!host.reversal&&!host.view)||inner!=10,"host reversal/view cannot create an adopted baseline");
    require(!host.no_effect||inner==5,"no-effect witness requires one checkpoint event");return host;
}
struct HostIndexEntry {
    HostRequest request;U64 operation{},generation{};std::string state;
    bool operator==(const HostIndexEntry&)const=default;
};
using HostIndex=std::map<std::string,HostIndexEntry>;
std::string host_descriptor(const HostRequest& h){Wire w;put_host(w,h);return w.bytes;}
HostRequest parse_host_descriptor(std::string bytes){Wire w{std::move(bytes)};auto h=get_host(w,1,true);w.end();return h;}
std::string_view host_action(const HostRequest& h){return h.reversal?std::string_view(h.reversal->direction):h.checkpoint?"checkpoint":"operation";}
U64 host_original(const HostRequest& h){return h.reversal?h.reversal->original_operation:0;}
std::optional<HostIndexEntry> host_index_next(const std::optional<HostIndexEntry>& prior,const HostRequest& h,U64 operation,U64 gen,std::string_view state){
    require(operation>0&&gen>=h.base,"invalid host operation association");
    if(!prior){require(gen==h.base&&((h.checkpoint&&(state=="conversation_only"||(h.no_effect&&state=="conflict")))||(!h.checkpoint&&(state=="prepared"||state=="conflict"||state=="storage_blocked"||state=="prepare_failed"))),"host request first frame invalid");}
    else{
        require(prior->request==h&&prior->operation==operation&&(prior->state=="prepared"||prior->state=="recovery_required")&&!h.checkpoint,"host request reused or state mismatch");
        require((state=="committed"&&h.base<std::numeric_limits<U64>::max()&&gen==h.base+1)||(state=="recovery_required"&&gen==h.base),"invalid host terminal");
    }
    return HostIndexEntry{h,operation,gen,std::string(state)};
}
void project_host(HostIndex& index,const HostRequest& h,U64 operation,U64 gen,std::string_view state){
    // One physical journal is exactly one workspace/subject. The scope is
    // host-issued and independently verified in production; not a model ID.
    if(!index.empty()){auto& scope=index.begin()->second.request;require(scope.workspace==h.workspace&&scope.subject==h.subject&&scope.subject_kind==h.subject_kind,"foreign host journal scope");}
    if(h.reversal){auto original=index.find(h.reversal->original_request);require(original!=index.end()&&original->second.operation==h.reversal->original_operation&&
        original->second.state=="committed"&&!original->second.request.reversal&&!original->second.request.checkpoint,"host reversal original identity mismatch");}
    auto it=index.find(h.request_id);std::optional<HostIndexEntry> previous;if(it!=index.end())previous=it->second;
    auto next=host_index_next(previous,h,operation,gen,state);index.insert_or_assign(h.request_id,std::move(*next));
}
