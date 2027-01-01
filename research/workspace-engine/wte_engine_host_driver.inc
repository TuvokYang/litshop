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
// IDs are scoped, deterministic projections of the full validated commitment,
// not a new manifest store or standalone authority. Always keep/check full SHA.
host::Id typed_scoped_id(const host::Binding& b,std::string_view domain,std::string_view commitment){
    Wire w;w.str(domain);w.str(host_subject_name(b.subject));w.str(host_hex(b.workspace));w.str(host_hex(b.subject_id));w.str(commitment);return host_unhex<16>(sha256_bytes(w.bytes).substr(0,32));
}
host::DependencyRoot typed_dependency_root(const host::Binding& b,std::string_view compatibility,std::string_view closure){
    require(hash_shape(compatibility)&&hash_shape(closure),"invalid actual dependency commitment");Wire w;w.str(compatibility);w.str(closure);
    return {typed_scoped_id(b,"wte:fixture:dependency-manifest:v1",sha256_bytes(w.bytes)),host_unhex<32>(compatibility),host_unhex<32>(closure)};
}
std::optional<host::DependencyTransition> typed_dependency_transition(const HostRequest& h){
    if(!h.dependency)return {};
    const auto& d=*h.dependency;auto b=host_origin_binding(h);return host::DependencyTransition{typed_dependency_root(b,d.compatibility_before,d.root_before),typed_dependency_root(b,d.compatibility_after,d.root_after)};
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
    }else if(auto* p=std::get_if<host::PublishView>(&request.intent)){
        w.str("publish-typed-view");w.str(host_hex(p->view.view));w.str(host_hex(p->view.base_root));w.put(p->view.base_generation);w.put(static_cast<U64>(p->view.mode));
        w.str(host_hex(p->view.dependency.manifest));w.str(host_hex(p->view.dependency.compatibility));w.str(host_hex(p->view.dependency.closure));w.str(host_hex(p->sealed_effect));
    }else throw std::runtime_error("typed driver cannot publish unknown intent");
    return sha256_bytes(w.bytes);
}
class FixtureEngineOperationPort final:public host::OperationPort {
    Engine& engine_;const host::Binding binding_;
    struct Stage {host::StageBlob proof;std::string bytes;};
    struct Staged {host::Preview preview;HostRequest actual;std::optional<Pending> pending;};
    struct OpenView {host::PrivateViewPin pin;HostViewWitness witness;std::unique_ptr<View> view;};
    struct SealedView {host::PublishView receipt;Engine::SealedTypedView sealed;};
    std::map<host::Id,Stage> stages_;std::map<host::Id,Staged> previews_;
    std::map<host::Id,OpenView> open_views_;std::map<host::Id,SealedView> sealed_views_;
    U64 next_review_=0,next_view_=0;bool drop_reply_=false;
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
    OpenView& open_view(const host::PrivateViewPin& pin,const host::Guard& guard){
        auto it=open_views_.find(pin.view);require(it!=open_views_.end()&&it->second.pin==pin&&guard(),"foreign or closed typed view pin");return it->second;
    }
    std::string_view stage_bytes(const host::StageBlob& proof){
        auto stage=stages_.find(proof.private_slot);require(stage!=stages_.end()&&stage->second.proof==proof,"host stage receipt unavailable");return stage->second.bytes;
    }
    host::Receipt project(const HostIndexEntry& row,const host::Guard& guard){
        const auto& h=row.request;
        host::Outcome outcome;if(row.state=="committed")outcome=host::Outcome::Committed;
        else if(row.state=="conversation_only")outcome=host::Outcome::NoFileEffect;
        else if(row.state=="prepared")outcome=host::Outcome::PreparedPending;
        else if(row.state=="recovery_required")outcome=host::Outcome::RecoveryRequired;
        else if(row.state=="conflict")outcome=host::Outcome::Conflict;
        else if(row.state=="storage_blocked")outcome=host::Outcome::StorageBlocked;
        else if(row.state=="prepare_failed")outcome=host::Outcome::PrepareFailed;
        else throw std::runtime_error("unknown authoritative host state");
        host::Receipt result{host_origin_binding(h),host_unhex<16>(h.request_id),outcome,h.base,row.generation,row.operation,{}, {}, {}};
        if(outcome==host::Outcome::Committed){result.changes=engine_.fixture_typed_driver_history(row,guard);result.dependency=typed_dependency_transition(h);if(h.reversal)result.reverses=h.reversal->original_operation;}
        require(host::valid_history_receipt(result),"invalid authoritative driver receipt");return result;
    }
public:
    FixtureEngineOperationPort(Engine& engine,host::Binding scope):engine_(engine),binding_(std::move(scope)){require(host::valid(binding_),"invalid local driver binding");}
    host::StageBlob fixture_stage(host::Id slot,std::string bytes){
        require(host::valid(slot)&&bytes.size()<=FILE_LIMIT,"invalid local stage slot");host::StageBlob proof{slot,host_unhex<32>(sha256_bytes(bytes)),bytes.size()};
        require(stages_.emplace(slot,Stage{proof,std::move(bytes)}).second,"stage slot replay");return proof;
    }
    host::PrivateViewPin fixture_open_view(const std::vector<Path>& selected,const host::Digest& compatibility,const host::Guard& guard){
        require(guard()&&next_view_<std::numeric_limits<U64>::max(),"typed view owner unavailable");auto view=std::make_unique<View>(engine_.begin(Intent::Typed));
        Wire identity;identity.str("wte:fixture:view-instance:v1");identity.str(host_hex(binding_.lease));identity.put(binding_.writer_epoch);identity.put(++next_view_);identity.put(engine_.generation());
        auto id=sha256_bytes(identity.bytes).substr(0,32);auto witness=engine_.fixture_pin_typed_view(*view,id,selected,host_hex(compatibility));
        host::PrivateViewPin pin{host_unhex<16>(witness.view_id),typed_scoped_id(binding_,"wte:fixture:base-root:v1",witness.base_digest),engine_.generation(),typed_dependency_root(binding_,witness.compatibility,witness.dependency_root),host::ViewMode::TypedLogical};
        require(guard()&&open_views_.emplace(pin.view,OpenView{pin,std::move(witness),std::move(view)}).second,"typed view pin replay");return pin;
    }
    std::string fixture_view_read(const host::PrivateViewPin& pin,const Path& relative,const host::Guard& guard){
        require(host::relative_shape(relative),"typed view read path unavailable");return open_view(pin,guard).view->read(relative);
    }
    void fixture_view_mutate(const host::PrivateViewPin& pin,const host::TypedFile& mutation,const host::Guard& guard){
        auto& open=open_view(pin,guard);require(host::relative_shape(mutation.relative_path)&&mutation.expected_before&&
            (mutation.action==host::TypedAction::Replace||mutation.action==host::TypedAction::Delete)&&mutation.after.has_value()==(mutation.action==host::TypedAction::Replace),"typed view mutation shape unavailable");
        require(host_unhex<32>(sha256_bytes(open.view->read(mutation.relative_path)))==*mutation.expected_before&&guard(),"typed view exact before bytes differ");
        if(mutation.after){auto bytes=stage_bytes(*mutation.after);require(guard(),"typed view revoked");open.view->replace(mutation.relative_path,bytes);}else open.view->erase(mutation.relative_path);
    }
    void fixture_view_ordinary_output(const host::PrivateViewPin& pin,const Path& relative,const host::StageBlob& proof,const host::Guard& guard){
        auto& open=open_view(pin,guard);require(host::relative_shape(relative)&&guard(),"typed output scope unavailable");
        // Private new result ONLY. seal() must not silently turn this into a
        // protected change or publish it to the live workspace. Separate
        // ordinary output publication is outside this typed adapter.
        open.view->create(relative,stage_bytes(proof));
    }
    host::PublishView fixture_seal_view(const host::PrivateViewPin& pin,const host::Digest& after_compatibility,const host::Guard& guard){
        auto& open=open_view(pin,guard);require(pin.base_generation==engine_.generation(),"stale typed view cannot seal");
        auto sealed=engine_.fixture_seal_typed_view(*open.view,open.witness,host_hex(after_compatibility));
        host::PublishView receipt{pin,host_unhex<32>(sealed.witness.sealed_effect)};
        auto id=pin.view;open_views_.erase(id); // consumed; no further writes/read-through alias
        require(guard()&&sealed_views_.emplace(id,SealedView{receipt,std::move(sealed)}).second,"typed sealed view replay");return receipt;
    }
    Engine::ReviewedHostRecovery fixture_prepare_recovery(const host::Id& request,U64 operation,const host::Guard& guard){
        return engine_.fixture_review_host_recovery(binding_,request,operation,guard);
    }
    Engine::RecoveryResult fixture_apply_recovery(Engine::ReviewedHostRecovery&& review,const host::Approval& approval,const host::Guard& guard,const std::function<U64()>& clock){
        auto result=engine_.fixture_approve_host_recovery(std::move(review),approval,binding_,guard,clock);
        if(std::exchange(drop_reply_,false)&&result.authority)return {host::Outcome::TransportUnknown,{}}; // same inspection identity, no new file action
        return result;
    }
    void fixture_drop_next_reply(){drop_reply_=true;}
    host::Preview prepare(const host::Request& request,const host::Guard& guard)override{
        require(host::valid(request)&&request.binding==binding_&&guard()&&request.base_generation==engine_.generation(),"typed driver review scope changed");
        require(!lookup(binding_,request.request_id,guard)&&!previews_.contains(request.request_id),"existing request; inspect authority, never re-execute");
        auto actual=origin(request);std::optional<Pending> pending;std::vector<host::Change> changes;
        if(auto* typed=std::get_if<host::TypedFile>(&request.intent)){
            std::string_view bytes;if(typed->after)bytes=stage_bytes(*typed->after);
            pending=engine_.fixture_prepare_typed_driver(*typed,bytes);
            if(pending->changes.empty())require(pending->no_effect&&pending->no_effect->path==typed->relative_path&&typed->expected_before&&
                host_unhex<32>(pending->no_effect->sha256)==*typed->expected_before,"direct no-effect requires exact original witness");
            actual=engine_.fixture_review_host_request(std::move(actual),*pending);changes=engine_.fixture_typed_driver_preview(actual,*pending);
        }else if(auto* published=std::get_if<host::PublishView>(&request.intent)){
            auto it=sealed_views_.find(published->view.view);require(it!=sealed_views_.end()&&it->second.receipt==*published&&guard(),"unknown/changed or consumed sealed view");
            auto sealed=std::move(it->second.sealed);sealed_views_.erase(it); // review consumes the exact private seal once
            actual.view=std::move(sealed.witness);actual.dependency=std::move(sealed.dependency);pending=std::move(sealed.pending);
            actual=engine_.fixture_review_host_request(std::move(actual),*pending);changes=engine_.fixture_typed_driver_preview(actual,*pending);
        }else{
            auto& reversal=std::get<host::Reverse>(request.intent);require(lookup(binding_,reversal.original_request,guard).has_value(),"reversal authority unavailable");
            actual=engine_.fixture_review_host_reversal(std::move(actual));changes=engine_.fixture_typed_driver_reversal_preview(actual);
        }
        host::Preview preview{request,host_unhex<16>(actual.review_id),host_unhex<32>(actual.review_digest),std::move(changes),typed_dependency_transition(actual),actual.checkpoint};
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
    host::TimelinePage timeline(const host::Binding& current,const std::optional<host::TimelineCursor>& cursor,U64 limit,const host::Guard& guard)override{
        require(current==binding_&&guard(),"driver timeline reader scope unavailable");
        return engine_.fixture_host_timeline(current,cursor,limit,guard);
    }
    void discard_unpublished(const host::Preview& preview)noexcept override{
        auto it=previews_.find(preview.request.request_id);if(it!=previews_.end()&&it->second.preview==preview)previews_.erase(it);
    }
};
