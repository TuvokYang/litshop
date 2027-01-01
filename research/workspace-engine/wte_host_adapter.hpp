#pragma once
// Research-only narrow host-to-WTE contract. NOT a new journal, file provider,
// process launch, authorization mechanism, or production WorkspaceLease. The
// actual owner review, history CAS, bytes/stamps, and durability belong to the
// existing host + authoritative Engine. This adapter never sees absolute paths.
#include <algorithm>
#include <array>
#include <cstdint>
#include <functional>
#include <limits>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <utility>
#include <variant>
#include <vector>

namespace wte::host {
using U64=std::uint64_t;
using Id=std::array<std::uint8_t,16>;
using Digest=std::array<std::uint8_t,32>;
inline void require(bool ok,const char* reason){if(!ok)throw std::runtime_error(reason);}
inline bool valid(const Id& id){return std::any_of(id.begin(),id.end(),[](auto b){return b!=0;});}
// Syntactic transport bounds only. Path identity, aliases, reserved names,
// sensitive files, case normalization and physical scope remain host proofs.
inline bool relative_shape(const std::string& path){
    if(path.empty()||path.size()>4096||path.front()=='/'||path.back()=='/')return false;
    std::size_t at=0;while(at<path.size()){
        const auto end=path.find('/',at);const auto n=end==std::string::npos?path.size()-at:end-at;
        const auto component=path.substr(at,n);if(component.empty()||component=="."||component=="..")return false;
        for(unsigned char c:component)if(c<32||c==127||c=='\\'||c==':')return false;
        if(end==std::string::npos)break;
        at=end+1;
    }return true;
}
enum class Subject {Study,IndependentChat};
struct Binding {
    Subject subject;Id workspace,subject_id,actor,session,lease;std::optional<Id> task;
    U64 project_revision{},policy_revision{},writer_epoch{};
    bool operator==(const Binding&)const=default;
};
inline bool valid(const Binding& b){return valid(b.workspace)&&valid(b.subject_id)&&valid(b.actor)&&valid(b.session)&&valid(b.lease)&&b.writer_epoch>0&&
    (!b.task||valid(*b.task))&&(b.subject==Subject::Study||b.subject==Subject::IndependentChat);}
struct StageBlob {Id private_slot;Digest sha256;U64 bytes{};bool operator==(const StageBlob&)const=default;};
enum class TypedAction {Create,Replace,Delete};
struct TypedFile {
    TypedAction action;std::string relative_path;
    // Missing is an explicit existence expectation, not a hash wildcard.
    std::optional<Digest> expected_before;std::optional<StageBlob> after;
    bool operator==(const TypedFile&)const=default;
};
struct DependencyRoot {
    Id manifest;Digest compatibility,closure;
    bool operator==(const DependencyRoot&)const=default;
};
enum class ViewMode {TypedLogical,NativeReadOnly,NativePrivateMutable};
struct PrivateViewPin {
    Id view,base_root;U64 base_generation{};DependencyRoot dependency;
    ViewMode mode=ViewMode::TypedLogical;
    bool operator==(const PrivateViewPin&)const=default;
};
struct PublishView {PrivateViewPin view;Digest sealed_effect;bool operator==(const PublishView&)const=default;};
enum class ReverseDirection {Undo,Redo};
struct Reverse {ReverseDirection direction;Id original_request;U64 original_operation{};bool operator==(const Reverse&)const=default;};
using Intent=std::variant<TypedFile,PublishView,Reverse>;
struct Request {
    // Unique host-issued idempotency key, persisted in the SAME operation
    // journal in production, never generated anew on a response timeout.
    Binding binding;Id request_id;U64 base_generation{};Intent intent;
    bool operator==(const Request&)const=default;
};
inline bool valid(const DependencyRoot& d){return valid(d.manifest);}
inline bool valid(const Request& r){
    if(!valid(r.binding)||!valid(r.request_id))return false;
    if(auto* t=std::get_if<TypedFile>(&r.intent)){
        if(!relative_shape(t->relative_path)||(t->after&&!valid(t->after->private_slot)))return false;
        switch(t->action){case TypedAction::Create:return !t->expected_before&&t->after.has_value();
            case TypedAction::Replace:return t->expected_before&&t->after;
            case TypedAction::Delete:return t->expected_before&&!t->after;}
        return false;
    }
    if(auto* p=std::get_if<PublishView>(&r.intent))return valid(p->view.view)&&valid(p->view.base_root)&&valid(p->view.dependency)&&
        // Native namespace/process proof is deliberately unavailable here.
        p->view.mode==ViewMode::TypedLogical&&p->view.base_generation==r.base_generation;
    const auto& reverse=std::get<Reverse>(r.intent);return valid(reverse.original_request)&&reverse.original_request!=r.request_id&&reverse.original_operation>0&&
        (reverse.direction==ReverseDirection::Undo||reverse.direction==ReverseDirection::Redo);
}
struct VersionRef {
    Id version;Digest sha256,metadata_digest;U64 bytes{};
    bool operator==(const VersionRef&)const=default;
};
enum class FileClass {Protected,Dependency,Lockfile}; // assigned by host-reviewed scope, NOT filename guess
struct Change {
    std::string relative_path;std::optional<VersionRef> before,after;
    U64 before_revision{};FileClass scope=FileClass::Protected;
    bool operator==(const Change&)const=default;
};
struct DependencyTransition {
    DependencyRoot before,after;
    bool operator==(const DependencyTransition&)const=default;
};
struct Preview {
    Request request;Id review_id;Digest exact_review_digest;
    std::vector<Change> changes;std::optional<DependencyTransition> dependency;
    bool verified_no_file_effect=false; // only actual authority can determine
    bool operator==(const Preview&)const=default;
};
inline bool change_list_shape(const std::vector<Change>& changes,U64 base,const std::optional<DependencyTransition>& dependency){
    if(changes.size()>4096)return false;
    std::string previous;bool dependency_changed=false;
    for(const auto& c:changes){
        if(!relative_shape(c.relative_path)||(!previous.empty()&&previous>=c.relative_path)||c.before==c.after||
            (c.before&&!valid(c.before->version))||(c.after&&!valid(c.after->version))||(c.before&&c.after&&c.before->version==c.after->version)||c.before_revision>base)return false;
        previous=c.relative_path;
        switch(c.scope){case FileClass::Protected:break;case FileClass::Dependency:case FileClass::Lockfile:dependency_changed=true;break;default:return false;}
    }
    // Dependency transition is carried by the exact SAME operation preview,
    // never an independent dependency commit or a read-only reuse mutation.
    if(dependency_changed!=dependency.has_value())return false;
    return !dependency||(valid(dependency->before)&&valid(dependency->after)&&dependency->before!=dependency->after);
}
inline bool valid(const Preview& p){
    if(!valid(p.request)||!valid(p.review_id)||p.verified_no_file_effect!=p.changes.empty()||!change_list_shape(p.changes,p.request.base_generation,p.dependency))return false;
    if(auto* typed=std::get_if<TypedFile>(&p.request.intent)){
        if(p.changes.empty())return typed->action==TypedAction::Replace&&typed->expected_before&&typed->after&&*typed->expected_before==typed->after->sha256;
        if(p.changes.size()!=1)return false;
        const auto& c=p.changes.front();if(c.relative_path!=typed->relative_path||c.before.has_value()!=typed->expected_before.has_value()||c.after.has_value()!=typed->after.has_value())return false;
        if(c.before&&c.before->sha256!=*typed->expected_before)return false;
        if(c.after&&(c.after->sha256!=typed->after->sha256||c.after->bytes!=typed->after->bytes))return false;
    }
    if(auto* view=std::get_if<PublishView>(&p.request.intent);view&&p.dependency&&p.dependency->before!=view->view.dependency)return false;
    if(std::holds_alternative<Reverse>(p.request.intent)&&p.changes.empty())return false;
    return true;
}
enum class Outcome {Committed,NoFileEffect,Denied,Conflict,RecoveryRequired,TransportUnknown,PreparedPending,StorageBlocked,PrepareFailed};
struct Receipt {
    Binding binding;Id request_id;Outcome outcome;U64 base_generation{};std::optional<U64> current_generation;
    // Native journal sequence/operation identity, not an adapter-assigned ID.
    std::optional<U64> journal_operation;std::optional<U64> reverses;
    std::vector<Change> changes;std::optional<DependencyTransition> dependency;
};
inline Receipt nonterminal(const Request& request,Outcome state){return {request.binding,request.request_id,state,request.base_generation,{},{},{},{},{}};}
inline bool matches(const Preview& preview,const Receipt& receipt){
    if(receipt.binding!=preview.request.binding||receipt.request_id!=preview.request.request_id||receipt.base_generation!=preview.request.base_generation)return false;
    if(receipt.outcome==Outcome::Committed){
        if(preview.verified_no_file_effect||!receipt.journal_operation||!*receipt.journal_operation||receipt.base_generation==std::numeric_limits<U64>::max()||
            receipt.current_generation!=receipt.base_generation+1||receipt.changes!=preview.changes||receipt.dependency!=preview.dependency)return false;
        if(auto* reverse=std::get_if<Reverse>(&preview.request.intent))return receipt.reverses==reverse->original_operation&&receipt.journal_operation!=receipt.reverses;
        return !receipt.reverses;
    }
    if(receipt.outcome==Outcome::NoFileEffect)return preview.verified_no_file_effect&&receipt.current_generation==receipt.base_generation&&receipt.changes.empty()&&!receipt.dependency&&!receipt.reverses&&(!receipt.journal_operation||*receipt.journal_operation);
    // Pending/conflict status may have an actual authority operation ID but
    // cannot present uncommitted changes as successful published history.
    return (receipt.outcome==Outcome::Denied||receipt.outcome==Outcome::Conflict||receipt.outcome==Outcome::RecoveryRequired||receipt.outcome==Outcome::StorageBlocked||receipt.outcome==Outcome::PrepareFailed)&&
        (!receipt.current_generation||*receipt.current_generation>=receipt.base_generation)&&receipt.changes.empty()&&!receipt.dependency&&!receipt.reverses&&(!receipt.journal_operation||*receipt.journal_operation);
}
inline bool valid_history_receipt(const Receipt& r){
    if(!valid(r.binding)||!valid(r.request_id)||!change_list_shape(r.changes,r.base_generation,r.dependency)||
        (r.journal_operation&&!*r.journal_operation))return false;
    if(r.outcome==Outcome::Committed)return !r.changes.empty()&&r.journal_operation&&r.base_generation<std::numeric_limits<U64>::max()&&
        r.current_generation==r.base_generation+1&&(!r.reverses||(*r.reverses>0&&r.reverses!=r.journal_operation));
    if(r.outcome==Outcome::PreparedPending)return r.journal_operation&&r.changes.empty()&&!r.dependency&&!r.reverses&&r.current_generation==r.base_generation;
    if(r.outcome==Outcome::NoFileEffect)return r.changes.empty()&&!r.dependency&&!r.reverses&&r.current_generation==r.base_generation;
    return (r.outcome==Outcome::Denied||r.outcome==Outcome::Conflict||r.outcome==Outcome::RecoveryRequired||r.outcome==Outcome::StorageBlocked||r.outcome==Outcome::PrepareFailed)&&r.changes.empty()&&!r.dependency&&!r.reverses&&
        (!r.current_generation||*r.current_generation>=r.base_generation);
}

// Read-only derived view of the SAME verified journal. The ordinal is an
// existing replay-event position, NOT the underlying journal frame sequence
// (baseline/metadata frames need not be events). No native execution grant,
// independent audit table, path or file content enters this projection.
enum class TimelineAction {Operation,PublishView,Undo,Redo,Checkpoint,RecoveryContinue};
enum class TimelineState {Prepared,Committed,ConversationOnly,Conflict,RecoveryRequired,StorageBlocked,PrepareFailed,RecoveryAdmitted};
struct EffectCounts {
    U64 created{},modified{},deleted{};
    bool operator==(const EffectCounts&)const=default;
};
inline bool valid(const EffectCounts& e){return e.created<=4096&&e.modified<=4096&&e.deleted<=4096&&
    e.created+e.modified+e.deleted>0&&e.created+e.modified+e.deleted<=4096;}
inline EffectCounts effect_counts(const std::vector<Change>& changes){
    EffectCounts e;
    require(!changes.empty()&&changes.size()<=4096,"effect count unavailable");
    for(const auto& c:changes){require(c.before!=c.after,"effect count requires actual reviewed delta");
        if(c.before&&c.after)++e.modified;else if(c.after)++e.created;else if(c.before)++e.deleted;else throw std::runtime_error("empty effect");}
    require(valid(e),"effect count bound");return e;
}
inline bool same_subject(const Binding& a,const Binding& b){
    return a.workspace==b.workspace&&a.subject==b.subject&&a.subject_id==b.subject_id;
}
struct TimelineEvent {
    U64 event_ordinal{},journal_operation{},base_generation{},generation{},at_ms{};
    Id request_id;
    Binding origin,acting;
    TimelineAction action;
    TimelineState phase,current_state;
    std::optional<U64> reverses;
    // Reviewed plan versus durable COMMITTED file effects. Never convert a
    // prepared/recovery-required/uncertain phase into published byte changes.
    std::optional<EffectCounts> reviewed,published;
    bool operator==(const TimelineEvent&)const=default;
};
// Ephemeral direct-host cursor. Its weak identity is deliberately NOT a
// serialized token/authority; a newly opened Engine or changed scope/head
// requires a fresh page. The projection has no mutable lease or file access.
struct TimelineCursor {
    std::weak_ptr<const void> instance;
    Digest head;
    U64 after_event{};
};
struct TimelinePage {
    Digest head;
    U64 scanned_through{},snapshot_events{};
    std::vector<TimelineEvent> rows;
    std::optional<TimelineCursor> next;
};
constexpr U64 TIMELINE_ROWS=64,TIMELINE_SCAN=256;
inline bool valid_timeline_event(const TimelineEvent& r,const Binding& scope){
    if(!r.event_ordinal||!r.journal_operation||!valid(r.request_id)||!valid(r.origin)||!valid(r.acting)||
        !same_subject(r.origin,scope)||!same_subject(r.acting,scope)||
        (r.reverses&&(!*r.reverses||*r.reverses==r.journal_operation)))return false;
    switch(r.action){
        case TimelineAction::Undo:case TimelineAction::Redo:
            if(!r.reverses||r.acting!=r.origin)return false;
            break;
        case TimelineAction::RecoveryContinue:
            if(r.phase!=TimelineState::RecoveryAdmitted)return false;
            break;
        case TimelineAction::Operation:case TimelineAction::PublishView:case TimelineAction::Checkpoint:
            if(r.reverses||r.acting!=r.origin)return false;
            break;
        default:return false;
    }
    if((r.action==TimelineAction::RecoveryContinue)!=(r.phase==TimelineState::RecoveryAdmitted))return false;
    if(r.current_state==TimelineState::RecoveryAdmitted)return false;
    if(r.phase==TimelineState::Committed)return r.current_state==r.phase&&r.base_generation<std::numeric_limits<U64>::max()&&
        r.generation==r.base_generation+1&&!r.reviewed&&r.published&&valid(*r.published);
    if(r.generation!=r.base_generation||r.published)return false;
    const bool pending=r.current_state==TimelineState::Prepared||r.current_state==TimelineState::RecoveryRequired||r.current_state==TimelineState::Committed;
    switch(r.phase){
        case TimelineState::Prepared:return pending&&r.reviewed&&valid(*r.reviewed)&&r.action!=TimelineAction::Checkpoint;
        case TimelineState::RecoveryRequired:case TimelineState::RecoveryAdmitted:return pending&&!r.reviewed;
        case TimelineState::ConversationOnly:return r.current_state==r.phase&&r.action==TimelineAction::Checkpoint&&!r.reviewed;
        case TimelineState::Conflict:case TimelineState::StorageBlocked:case TimelineState::PrepareFailed:return r.current_state==r.phase&&!r.reviewed;
        default:return false;
    }
}
inline bool valid_timeline_page(const TimelinePage& p,const Binding& scope,const std::optional<TimelineCursor>& cursor,U64 limit){
    if(!valid(scope)||!limit||limit>TIMELINE_ROWS||p.rows.size()>limit||
        !std::any_of(p.head.begin(),p.head.end(),[](auto b){return b!=0;}))return false;
    auto start=cursor?cursor->after_event:0;
    if(cursor&&(cursor->instance.expired()||cursor->head!=p.head||!start))return false;
    if(p.scanned_through<start||p.scanned_through>p.snapshot_events||p.scanned_through-start>TIMELINE_SCAN||
        (start<p.snapshot_events&&p.scanned_through==start))return false;
    auto previous=start;
    for(const auto& row:p.rows){if(row.event_ordinal<=previous||row.event_ordinal>p.scanned_through||!valid_timeline_event(row,scope))return false;previous=row.event_ordinal;}
    if(p.next.has_value()!=(p.scanned_through<p.snapshot_events))return false;
    if(p.next){auto instance=p.next->instance.lock();if(!instance||p.next->head!=p.head||p.next->after_event!=p.scanned_through||
        (cursor&&cursor->instance.lock()!=instance))return false;}
    return true;
}
struct Approval {Binding binding;Id request_id,review_id;Digest exact_review_digest;U64 deadline_tick{};bool allowed=false;};
using Guard=std::function<bool()>;
// This port belongs to the authoritative existing Engine. It MUST persist
// request identity alongside original intent/terminal for idempotency; an
// adapter-side SQLite request table is not sufficient. No file operation here.
struct OperationPort {
    virtual ~OperationPort()=default;
    virtual Preview prepare(const Request&,const Guard&)=0;
    // Synchronous lifetime: never retain a Guard/reference after return. The
    // port performs its own actual owner/transaction fence through publication.
    virtual Receipt apply(const Preview&,const Approval&,const Guard&)=0;
    virtual std::optional<Receipt> inspect(const Binding&,const Id&,const Guard&)=0;
    virtual TimelinePage timeline(const Binding&,const std::optional<TimelineCursor>&,U64,const Guard&){throw std::runtime_error("operation timeline unavailable");}
    virtual void discard_unpublished(const Preview&)noexcept=0;
};
class Bridge;
class Prepared {
    friend class Bridge;
    OperationPort* owner_{};std::unique_ptr<Preview> preview_;
    Prepared(OperationPort& port,Preview p):owner_(&port),preview_(std::make_unique<Preview>(std::move(p))){}
    void discard()noexcept{if(owner_&&preview_)owner_->discard_unpublished(*preview_);owner_=nullptr;preview_.reset();}
public:
    Prepared(const Prepared&)=delete;Prepared& operator=(const Prepared&)=delete;
    Prepared(Prepared&& other)noexcept:owner_(std::exchange(other.owner_,nullptr)),preview_(std::move(other.preview_)){other.preview_.reset();}
    Prepared& operator=(Prepared&&)=delete;
    ~Prepared(){discard();}
    const Preview& preview()const{require(owner_&&static_cast<bool>(preview_),"consumed preview");return *preview_;}
};
class Bridge {
    OperationPort& port_;
public:
    explicit Bridge(OperationPort& p):port_(p){}
    Prepared prepare(const Request& r,const Guard& current){
        require(valid(r)&&current(),"request or scope unavailable");auto preview=port_.prepare(r,current);
        require(preview.request==r,"foreign preview");
        bool live=false;try{live=current();}catch(...){/* fail closed */}
        if(!valid(preview)||!live){
            // The authoritative port owns private preview disposal, and must
            // check its scoped token before reclaiming anything.
            port_.discard_unpublished(preview);throw std::runtime_error("unverified preview");
        }
        return Prepared(port_,std::move(preview));
    }
    Receipt apply(Prepared&& pending,const Approval& approval,const Guard& current,const std::function<U64()>& now){
        require(pending.owner_==&port_&&static_cast<bool>(pending.preview_),"foreign or consumed preview");
        auto preview=std::move(*pending.preview_);pending.owner_=nullptr;pending.preview_.reset(); // single send
        auto authorized=[&]{return approval.allowed&&approval.binding==preview.request.binding&&approval.request_id==preview.request.request_id&&
            approval.review_id==preview.review_id&&approval.exact_review_digest==preview.exact_review_digest&&current()&&now()<approval.deadline_tick;};
        bool allowed=false;try{allowed=authorized();}catch(...){/* fail closed */}
        if(!allowed){port_.discard_unpublished(preview);return nonterminal(preview.request,Outcome::Denied);}
        try{
            auto actual=port_.apply(preview,approval,authorized); // port rechecks guard under own write boundary
            if(matches(preview,actual))return actual; // never rewrite durable success due to later delivery revocation
        }catch(...){/* ambiguous: authority may already have committed; inspect, never resend */}
        return nonterminal(preview.request,Outcome::TransportUnknown);
    }
    std::optional<Receipt> inspect(const Binding& scope,const Id& request,const Guard& current){
        require(valid(scope)&&valid(request)&&current(),"operation inspection unavailable");
        auto receipt=port_.inspect(scope,request,current);
        // Current owner/reader scope is distinct from immutable origin. A new
        // authorized lease or another permitted actor can inspect old history,
        // not mutate it; actual project/chat read authority remains in port.
        require(!receipt||(receipt->binding.workspace==scope.workspace&&receipt->binding.subject==scope.subject&&
            receipt->binding.subject_id==scope.subject_id&&receipt->request_id==request&&valid_history_receipt(*receipt)),"foreign operation history");
        require(current(),"operation inspection revoked");return receipt;
    }
    TimelinePage timeline(const Binding& scope,const std::optional<TimelineCursor>& cursor,U64 limit,const Guard& current){
        require(valid(scope)&&limit>0&&limit<=TIMELINE_ROWS&&current(),"operation timeline unavailable");
        auto page=port_.timeline(scope,cursor,limit,current);
        require(valid_timeline_page(page,scope,cursor,limit)&&current(),"invalid or revoked operation timeline");return page;
    }
};
}
