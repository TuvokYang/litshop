// Local research-only typed driver from the previous OperationPort contract
// into the SAME actual Engine/SQLite authority. No IPC/MXC/native view, no
// filesystem paths supplied except reviewed relative path and private stage
// bytes from the fixture host. Pending map is ephemeral draft ownership only.
std::string host_subject_name(host::Subject subject){require(subject==host::Subject::Study||subject==host::Subject::IndependentChat,"invalid host subject");return subject==host::Subject::Study?"study":"chat";}
host::Binding host_origin_binding(const HostRequest& h){
    require(h.subject_kind=="study"||h.subject_kind=="chat","invalid origin subject");
    return {h.subject_kind=="study"?host::Subject::Study:host::Subject::IndependentChat,host_unhex<16>(h.workspace),host_unhex<16>(h.subject),host_unhex<16>(h.actor),
        host_unhex<16>(h.session),host_unhex<16>(h.lease),h.task.empty()?std::optional<host::Id>{}:std::optional<host::Id>{host_unhex<16>(h.task)},h.project_revision,h.policy_revision,h.writer_epoch};
}
std::string typed_driver_request_digest(const host::Request& request){
    const auto& b=request.binding;Wire w;w.str("wte:fixture:typed-host-request:v1");w.str(host_subject_name(b.subject));w.str(host_hex(b.workspace));w.str(host_hex(b.subject_id));
    w.str(host_hex(b.actor));w.str(host_hex(b.session));w.str(host_hex(b.lease));w.str(b.task?host_hex(*b.task):"");w.put(b.project_revision);w.put(b.policy_revision);w.put(b.writer_epoch);
    w.str(host_hex(request.request_id));w.put(request.base_generation);
    if(auto* t=std::get_if<host::TypedFile>(&request.intent)){
        w.str("typed-file");w.put(static_cast<U64>(t->action));w.str(t->relative_path);w.put(t->expected_before?1:0);if(t->expected_before)w.str(host_hex(*t->expected_before));
        w.put(t->after?1:0);if(t->after){w.str(host_hex(t->after->private_slot));w.str(host_hex(t->after->sha256));w.put(t->after->bytes);}
    }else if(auto* r=std::get_if<host::Reverse>(&request.intent)){
        w.str("reverse");w.put(static_cast<U64>(r->direction));w.str(host_hex(r->original_request));w.put(r->original_operation);
    }else throw std::runtime_error("typed driver cannot publish unbound private views");
    return sha256_bytes(w.bytes);
}
class FixtureEngineOperationPort final:public host::OperationPort {
    Engine& engine_;const host::Binding binding_;
    struct Stage {host::StageBlob proof;std::string bytes;};
    struct Staged {host::Preview preview;HostRequest actual;std::optional<Pending> pending;};
    std::map<host::Id,Stage> stages_;std::map<host::Id,Staged> previews_;
    U64 next_review_=0;bool drop_reply_=false;
    HostRequest origin(const host::Request& request){
        require(host::valid(request)&&request.binding==binding_&&next_review_<std::numeric_limits<U64>::max(),"fixture driver scope or review counter changed");
        const auto& b=request.binding;HostRequest h;h.request_id=host_hex(request.request_id);h.request_digest=typed_driver_request_digest(request);
        // Fixture-local unique preview nonce. Production needs securely issued
        // one-use host challenge and real review/session proof, not this nonce.
        Wire nonce;nonce.str("wte:fixture:review:v1");nonce.str(host_hex(b.lease));nonce.str(h.request_digest);nonce.put(++next_review_);
        h.review_id=sha256_bytes(nonce.bytes).substr(0,32);h.workspace=host_hex(b.workspace);h.subject_kind=host_subject_name(b.subject);h.subject=host_hex(b.subject_id);
        h.actor=host_hex(b.actor);h.task=b.task?host_hex(*b.task):"";h.session=host_hex(b.session);h.lease=host_hex(b.lease);h.project_revision=b.project_revision;h.policy_revision=b.policy_revision;h.writer_epoch=b.writer_epoch;h.base=request.base_generation;
        if(auto* reversal=std::get_if<host::Reverse>(&request.intent))h.reversal=HostReversal{host_hex(reversal->original_request),reversal->direction==host::ReverseDirection::Undo?"undo":"redo",reversal->original_operation};
        return h;
    }
    std::optional<HostIndexEntry> lookup(const host::Binding& current,const host::Id& request,const host::Guard& guard){
        require(current==binding_&&guard(),"driver reader scope unavailable");
        return engine_.fixture_inspect_host(host_hex(current.workspace),host_subject_name(current.subject),host_hex(current.subject_id),host_hex(request),guard);
    }
    host::Receipt project(const HostIndexEntry& row,const host::Guard& guard){
        const auto& h=row.request;require(!h.dependency,"sealed dependency-manifest driver not yet connected");
        host::Outcome outcome;if(row.state=="committed")outcome=host::Outcome::Committed;
        else if(row.state=="conversation_only")outcome=host::Outcome::NoFileEffect;
        else if(row.state=="prepared")outcome=host::Outcome::PreparedPending;
        else if(row.state=="recovery_required")outcome=host::Outcome::RecoveryRequired;
        else if(row.state=="conflict")outcome=host::Outcome::Conflict;
        else if(row.state=="storage_blocked")outcome=host::Outcome::StorageBlocked;
        else if(row.state=="prepare_failed")outcome=host::Outcome::PrepareFailed;
        else throw std::runtime_error("unknown authoritative host state");
        host::Receipt result{host_origin_binding(h),host_unhex<16>(h.request_id),outcome,h.base,row.generation,row.operation,{}, {}, {}};
        if(outcome==host::Outcome::Committed){result.changes=engine_.fixture_typed_driver_history(row,guard);if(h.reversal)result.reverses=h.reversal->original_operation;}
        require(host::valid_history_receipt(result),"invalid authoritative driver receipt");return result;
    }
public:
    FixtureEngineOperationPort(Engine& engine,host::Binding scope):engine_(engine),binding_(std::move(scope)){require(host::valid(binding_),"invalid local driver binding");}
    host::StageBlob fixture_stage(host::Id slot,std::string bytes){
        require(host::valid(slot)&&bytes.size()<=FILE_LIMIT,"invalid local stage slot");host::StageBlob proof{slot,host_unhex<32>(sha256_bytes(bytes)),bytes.size()};
        require(stages_.emplace(slot,Stage{proof,std::move(bytes)}).second,"stage slot replay");return proof;
    }
    void fixture_drop_next_reply(){drop_reply_=true;}
    host::Preview prepare(const host::Request& request,const host::Guard& guard)override{
        require(host::valid(request)&&request.binding==binding_&&guard()&&request.base_generation==engine_.generation(),"typed driver review scope changed");
        require(!std::holds_alternative<host::PublishView>(request.intent),"sealed private view driver not connected");
        require(!lookup(binding_,request.request_id,guard)&&!previews_.contains(request.request_id),"existing request; inspect authority, never re-execute");
        auto actual=origin(request);std::optional<Pending> pending;std::vector<host::Change> changes;
        if(auto* typed=std::get_if<host::TypedFile>(&request.intent)){
            std::string_view bytes;if(typed->after){auto stage=stages_.find(typed->after->private_slot);require(stage!=stages_.end()&&stage->second.proof==*typed->after,"host stage receipt unavailable");bytes=stage->second.bytes;}
            pending=engine_.fixture_prepare_typed_driver(*typed,bytes);actual=engine_.fixture_review_host_request(std::move(actual),*pending);changes=engine_.fixture_typed_driver_preview(actual,*pending);
        }else{
            // Actual authority resolves original request/op and saved versions;
            // this first driver does not synthesize dependency manifest IDs.
            auto& reversal=std::get<host::Reverse>(request.intent);auto original=lookup(binding_,reversal.original_request,guard);
            require(original&&!original->request.dependency,"dependency reversal driver not connected");
            actual=engine_.fixture_review_host_reversal(std::move(actual));changes=engine_.fixture_typed_driver_reversal_preview(actual);
        }
        host::Preview preview{request,host_unhex<16>(actual.review_id),host_unhex<32>(actual.review_digest),std::move(changes),{},actual.checkpoint};
        require(host::valid(preview)&&guard(),"typed driver actual preview unavailable");
        require(previews_.emplace(request.request_id,Staged{preview,std::move(actual),std::move(pending)}).second,"driver review replay");return preview;
    }
    host::Receipt apply(const host::Preview& preview,const host::Approval& approval,const host::Guard& guard)override{
        auto it=previews_.find(preview.request.request_id);require(it!=previews_.end()&&it->second.preview==preview&&preview.request.binding==binding_,"foreign/stale driver preview");
        require(approval.allowed&&approval.binding==binding_&&approval.request_id==preview.request.request_id&&approval.review_id==preview.review_id&&approval.exact_review_digest==preview.exact_review_digest&&guard(),"driver approval changed");
        auto draft=std::move(it->second);previews_.erase(it); // never reusable
        HostIndexEntry result;
        if(draft.pending){result=engine_.fixture_submit_host(draft.actual,[&]{auto p=std::move(*draft.pending);draft.pending.reset();return p;},guard);}
        else result=engine_.fixture_submit_host_reversal(draft.actual,guard);
        if(std::exchange(drop_reply_,false))throw std::runtime_error("fixture lost response after actual authority receipt");
        return project(result,guard);
    }
    std::optional<host::Receipt> inspect(const host::Binding& current,const host::Id& request,const host::Guard& guard)override{
        auto found=lookup(current,request,guard);if(!found)return {};auto result=project(*found,guard);require(guard(),"driver inspection revoked");return result;
    }
    void discard_unpublished(const host::Preview& preview)noexcept override{
        auto it=previews_.find(preview.request.request_id);if(it!=previews_.end()&&it->second.preview==preview)previews_.erase(it);
    }
};
