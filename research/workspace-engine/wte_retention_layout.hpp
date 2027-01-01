#pragma once
// Shared pure retained-slot layout classifier. This is not a filesystem,
// journal, publisher, owner proof or execution capability.
#include "wte_fs_capability.hpp"
#include <string>
#include <string_view>
#include <vector>
#include <optional>
#include <utility>
namespace wte::retention {
using namespace wte::fs;
// Exact synthetic ordinary metadata commitment is separate from content
// and the native stamp. It represents an independently re-proved canonical
// supported metadata witness (e.g. ACL/xattr/attributes), NOT a caller
// declaration of platform support, and excludes rename-volatile ctime.
// No physical metadata capture is implemented by this pure classifier.
struct Object {FileStamp stamp;std::string hash,metadata_hash;bool operator==(const Object&)const=default;};
enum class Kind {Absent,Ordinary,Unproved};
struct Slot {Kind kind=Kind::Absent;std::optional<Object> object;bool operator==(const Slot&)const=default;};
inline Slot present(Object o){return {Kind::Ordinary,std::move(o)};}
inline Slot unproved(){return {Kind::Unproved,{}};}
struct Layout {Slot live,stage,retained;bool operator==(const Layout&)const=default;};
enum class Primitive {InstallAbsent,SwapReplace,RetainThenInstall,RetainDelete};
struct Plan {Primitive method;std::optional<Object> before,after;bool operator==(const Plan&)const=default;};
enum class Position {Before,GapRetained,After,NameConflict,ConflictHeld,Uncertain};
inline bool hash_shape(std::string_view x){return x.size()==64&&x.find_first_not_of("0123456789abcdef")==x.npos;}
inline bool valid(const Object& x){return hash_shape(x.hash)&&hash_shape(x.metadata_hash)&&
    x.metadata_hash.find_first_not_of('0')!=std::string::npos&&x.stamp.id.object!=std::array<U64,2>{};}
inline bool ordinary(const Slot& s){return s.kind==Kind::Ordinary&&s.object&&valid(*s.object);}
inline bool absent(const Slot& s){return s.kind==Kind::Absent&&!s.object;}
inline bool exact(const Slot& s,const std::optional<Object>& expected){return expected?ordinary(s)&&s.object==expected:absent(s);}
inline bool moved(const Slot& s,const std::optional<Object>& expected){return expected?ordinary(s)&&same_renamed_object(expected->stamp,s.object->stamp)&&expected->hash==s.object->hash&&
    expected->metadata_hash==s.object->metadata_hash:absent(s);}
inline bool valid(const Plan& p){
    if((p.before&&!valid(*p.before))||(p.after&&!valid(*p.after))||(p.before&&p.after&&(p.before->stamp.id==p.after->stamp.id||!p.before->stamp.id.same_volume(p.after->stamp.id))))return false;
    switch(p.method){case Primitive::InstallAbsent:return !p.before&&p.after;case Primitive::SwapReplace:case Primitive::RetainThenInstall:return p.before&&p.after;case Primitive::RetainDelete:return p.before&&!p.after;}return false;
}
inline bool trusted_shape(const Plan& p,const Layout& l){
    // A caller must independently prove the three slots are distinct and
    // ordinary no-follow single-link files or truly absent on the same volume.
    // An unproved slot or duplicate object identity cannot be classified.
    std::vector<Identity> identities;const auto& volume=p.before?p.before->stamp.id:p.after->stamp.id;
    for(const auto* s:{&l.live,&l.stage,&l.retained}){
        if(absent(*s))continue;
        if(!ordinary(*s)||!s->object->stamp.id.same_volume(volume))return false;
        for(const auto& id:identities)if(id==s->object->stamp.id)return false;
        identities.push_back(s->object->stamp.id);
    }return true;
}
inline Position classify(const Plan& p,const Layout& l){
    if(!valid(p)||!trusted_shape(p,l))return Position::Uncertain;
    if(exact(l.live,p.before)&&exact(l.stage,p.after)&&absent(l.retained))return Position::Before;
    switch(p.method){
        case Primitive::InstallAbsent:
            if(moved(l.live,p.after)&&absent(l.stage)&&absent(l.retained))return Position::After;
            if(ordinary(l.live)&&exact(l.stage,p.after)&&absent(l.retained))return Position::NameConflict;
            break;
        case Primitive::SwapReplace:
            // Exchange's original after slot becomes the retention slot.
            if(moved(l.live,p.after)&&moved(l.stage,p.before)&&absent(l.retained))return Position::After;
            if(moved(l.live,p.after)&&ordinary(l.stage)&&absent(l.retained))return Position::ConflictHeld;
            break;
        case Primitive::RetainThenInstall:
            if(absent(l.live)&&exact(l.stage,p.after)&&moved(l.retained,p.before))return Position::GapRetained;
            if(moved(l.live,p.after)&&absent(l.stage)&&moved(l.retained,p.before))return Position::After;
            if(exact(l.live,p.before)&&exact(l.stage,p.after)&&ordinary(l.retained))return Position::NameConflict;
            if(ordinary(l.retained)&&(exact(l.stage,p.after)||(moved(l.live,p.after)&&absent(l.stage))))return Position::ConflictHeld;
            break;
        case Primitive::RetainDelete:
            if(absent(l.live)&&absent(l.stage)&&moved(l.retained,p.before))return Position::After;
            if(exact(l.live,p.before)&&absent(l.stage)&&ordinary(l.retained))return Position::NameConflict;
            if(absent(l.live)&&absent(l.stage)&&ordinary(l.retained))return Position::ConflictHeld;
            break;
    }
    return Position::Uncertain;
}
enum class Next {Hold,InstallExclusive,Exchange,MoveToRetentionExclusive,RecordObservedStepOnly,PathReadyForTerminal};
struct DurableStep {Position phase;Layout exact_layout;bool durable_sync_receipt;bool operator==(const DurableStep&)const=default;};
struct HostFacts {
    bool scope_and_namespace_verified=false; // includes parent/root identity, exclusive writer, active guard
    bool current_attempt_authorized=false; // never reconstructed from a past receipt
    bool exact_owned_syscall_witness=false; // this attempt performed the next step
    bool fresh_recovery_bound=false; // a new owner review of these exact observations + current prefix
};
inline std::optional<Position> successor(Primitive method,Position p){
    if(p==Position::Before)return method==Primitive::RetainThenInstall?Position::GapRetained:Position::After;
    if(p==Position::GapRetained&&method==Primitive::RetainThenInstall)return Position::After;
    return {};
}
inline bool immediate_observation(const Plan& p,const DurableStep& durable,const Layout& current){
    if(!durable.durable_sync_receipt||classify(p,durable.exact_layout)!=durable.phase)return false;
    const auto now=classify(p,current);
    if(successor(p.method,durable.phase)!=now)return false;
    // The second no-replace move never touches the retained original.
    // Its exact durable gap stamp/hash (including ctime) must survive;
    // same relocated object is not sufficient for an untouched slot.
    if(p.method==Primitive::RetainThenInstall&&durable.phase==Position::GapRetained)
        return current.retained==durable.exact_layout.retained;
    return true;
}
inline Next decide(const Plan& p,const DurableStep& durable,const Layout& current,const HostFacts& host){
    if(!host.scope_and_namespace_verified||!host.current_attempt_authorized||!durable.durable_sync_receipt||classify(p,durable.exact_layout)!=durable.phase)return Next::Hold;
    const auto now=classify(p,current);
    if(now!=Position::Before&&now!=Position::GapRetained&&now!=Position::After)return Next::Hold;
    if(current==durable.exact_layout){
        if(now==Position::After)return Next::PathReadyForTerminal; // ONLY a path prerequisite
        if(now==Position::GapRetained)return Next::InstallExclusive;
        if(p.method==Primitive::InstallAbsent)return Next::InstallExclusive;
        if(p.method==Primitive::SwapReplace)return Next::Exchange;
        return Next::MoveToRetentionExclusive;
    }
    // Unacknowledged syscall? Never execute it again just because a frame
    // is absent. Under separately proven current scope, only the immediate,
    // exact next phase can receive a re-observed step receipt after syncing.
    // No receipt for a skipped RetainThenInstall gap, no ctime drift on an
    // already recorded phase, and no backwards transition.
    if(immediate_observation(p,durable,current)&&(host.exact_owned_syscall_witness||host.fresh_recovery_bound))return Next::RecordObservedStepOnly;
    return Next::Hold;
}
struct CleanupFacts {bool original_terminal_verified,exact_retention_slot_bound,namespace_and_current_guard;};
inline bool cleanup_candidate(const Plan& p,const DurableStep& terminal,const Slot& current_retention,const CleanupFacts& facts){
    // Caller MUST verify the terminal belongs to this exact original
    // operation/request and unique retained slot. This pure predicate cannot
    // itself establish any such authority or delete a filesystem object.
    if(!facts.original_terminal_verified||!facts.exact_retention_slot_bound||!facts.namespace_and_current_guard||
        !terminal.durable_sync_receipt||terminal.phase!=Position::After||classify(p,terminal.exact_layout)!=Position::After||!p.before)return false;
    const auto& proved=p.method==Primitive::SwapReplace?terminal.exact_layout.stage:terminal.exact_layout.retained;
    return ordinary(proved)&&moved(proved,p.before)&&proved==current_retention;
}

} // namespace wte::retention
