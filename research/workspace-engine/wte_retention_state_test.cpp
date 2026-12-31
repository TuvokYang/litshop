// Pure research mapping of proposed retention layouts into a single pending
// operation. NO filesystem, journal implementation, authority, or syscall.
// Booleans are synthetic test inputs for future host/receipt proofs, never an
// authorization API. The actual Engine publisher is deliberately unchanged.
#include "wte_fs_capability.hpp"
#include "wte_sha256.hpp"
#include <iostream>
#include <vector>

namespace {
using namespace wte::fs;
void require(bool b,const char* what){if(!b)throw std::runtime_error(what);}
struct Object {FileStamp stamp;std::string hash;bool operator==(const Object&)const=default;};
enum class Kind {Absent,Ordinary,Unproved};
struct Slot {Kind kind=Kind::Absent;std::optional<Object> object;bool operator==(const Slot&)const=default;};
Slot present(Object o){return {Kind::Ordinary,std::move(o)};}
Slot unproved(){return {Kind::Unproved,{}};}
struct Layout {Slot live,stage,retained;bool operator==(const Layout&)const=default;};
enum class Primitive {InstallAbsent,SwapReplace,RetainThenInstall,RetainDelete};
struct Plan {Primitive method;std::optional<Object> before,after;};
enum class Position {Before,GapRetained,After,NameConflict,ConflictHeld,Uncertain};
bool hash_shape(std::string_view x){return x.size()==64&&x.find_first_not_of("0123456789abcdef")==x.npos;}
bool valid(const Object& x){return hash_shape(x.hash)&&x.stamp.id.object!=std::array<U64,2>{};}
bool ordinary(const Slot& s){return s.kind==Kind::Ordinary&&s.object&&valid(*s.object);}
bool absent(const Slot& s){return s.kind==Kind::Absent&&!s.object;}
bool exact(const Slot& s,const std::optional<Object>& expected){return expected?ordinary(s)&&s.object==expected:absent(s);}
bool moved(const Slot& s,const std::optional<Object>& expected){return expected?ordinary(s)&&same_renamed_object(expected->stamp,s.object->stamp)&&expected->hash==s.object->hash:absent(s);}
bool valid(const Plan& p){
    if((p.before&&!valid(*p.before))||(p.after&&!valid(*p.after))||(p.before&&p.after&&(p.before->stamp.id==p.after->stamp.id||!p.before->stamp.id.same_volume(p.after->stamp.id))))return false;
    switch(p.method){case Primitive::InstallAbsent:return !p.before&&p.after;case Primitive::SwapReplace:case Primitive::RetainThenInstall:return p.before&&p.after;case Primitive::RetainDelete:return p.before&&!p.after;}return false;
}
bool trusted_shape(const Plan& p,const Layout& l){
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
Position classify(const Plan& p,const Layout& l){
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
struct DurableStep {Position phase;Layout exact_layout;bool durable_sync_receipt;};
struct HostFacts {
    bool scope_and_namespace_verified=false; // includes parent/root identity, exclusive writer, active guard
    bool current_attempt_authorized=false; // never reconstructed from a past receipt
    bool exact_owned_syscall_witness=false; // this attempt performed the next step
    bool fresh_recovery_bound=false; // a new owner review of these exact observations + current prefix
};
std::optional<Position> successor(Primitive method,Position p){
    if(p==Position::Before)return method==Primitive::RetainThenInstall?Position::GapRetained:Position::After;
    if(p==Position::GapRetained&&method==Primitive::RetainThenInstall)return Position::After;
    return {};
}
Next decide(const Plan& p,const DurableStep& durable,const Layout& current,const HostFacts& host){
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
    if(successor(p.method,durable.phase)==now&&(host.exact_owned_syscall_witness||host.fresh_recovery_bound))return Next::RecordObservedStepOnly;
    return Next::Hold;
}
struct CleanupFacts {bool original_terminal_verified,exact_retention_slot_bound,namespace_and_current_guard;};
bool cleanup_candidate(const Plan& p,const DurableStep& terminal,const Slot& current_retention,const CleanupFacts& facts){
    // Caller MUST verify the terminal belongs to this exact original
    // operation/request and unique retained slot. This pure predicate cannot
    // itself establish any such authority or delete a filesystem object.
    if(!facts.original_terminal_verified||!facts.exact_retention_slot_bound||!facts.namespace_and_current_guard||
        !terminal.durable_sync_receipt||terminal.phase!=Position::After||classify(p,terminal.exact_layout)!=Position::After||!p.before)return false;
    const auto& proved=p.method==Primitive::SwapReplace?terminal.exact_layout.stage:terminal.exact_layout.retained;
    return ordinary(proved)&&moved(proved,p.before)&&proved==current_retention;
}
Object object(U64 inode,std::string_view bytes,U64 ctime=1){return {{{Host::Linux,{7,0},{inode,0}},bytes.size(),0600,{1,0},{static_cast<std::int64_t>(ctime),0}},wte::proof::sha256_bytes(bytes)};}
Object relocated(Object x,U64 ctime){x.stamp.changed={static_cast<std::int64_t>(ctime),0};return x;}
}
int main(){try{
    auto original=object(10,"before"),stage=object(11,"after"),foreign=object(12,"before"),foreign_new=object(13,"after");
    auto original_moved=relocated(original,2),stage_moved=relocated(stage,2),foreign_moved=relocated(foreign,2);
    const HostFacts active{true,true,false,false},own_step{true,true,true,false},fresh{true,true,false,true};
    const HostFacts no_namespace{false,true,true,true},old_approval{true,false,true,true};
    const Plan create{Primitive::InstallAbsent,{},stage};const Layout create_before{{},present(stage),{}},create_after{present(stage_moved),{}, {}};
    DurableStep create_pre{Position::Before,create_before,true},create_done{Position::After,create_after,true};
    require(decide(create,create_pre,create_before,active)==Next::InstallExclusive&&decide(create,create_pre,create_before,no_namespace)==Next::Hold&&decide(create,create_pre,create_before,old_approval)==Next::Hold,"active authorization/namespace mandatory for create");
    require(decide(create,create_pre,create_after,active)==Next::Hold&&decide(create,create_pre,create_after,fresh)==Next::RecordObservedStepOnly&&decide(create,create_pre,create_after,own_step)==Next::RecordObservedStepOnly&&decide(create,create_done,create_after,active)==Next::PathReadyForTerminal,"create recovery attempted syscall twice or terminal before receipt");
    require(classify(create,{present(foreign_new),present(stage),{}})==Position::NameConflict&&decide(create,create_pre,{present(foreign_new),present(stage),{}},fresh)==Next::Hold,"create occupied name admitted");
    std::cout<<"PASS exclusive creation path/receipt mapping: no overwrite, no re-execution of observed move, current authority mandatory\n";
    const Plan swap{Primitive::SwapReplace,original,stage};const Layout before{present(original),present(stage),{}},swapped{present(stage_moved),present(original_moved),{}};
    DurableStep swap_pre{Position::Before,before,true},swap_done{Position::After,swapped,true};const Layout held{present(stage_moved),present(foreign_moved),{}};
    require(decide(swap,swap_pre,before,active)==Next::Exchange&&decide(swap,swap_pre,swapped,fresh)==Next::RecordObservedStepOnly&&decide(swap,swap_done,swapped,active)==Next::PathReadyForTerminal,"swap expected ordered evidence");
    require(classify(swap,held)==Position::ConflictHeld&&decide(swap,swap_pre,held,fresh)==Next::Hold&&classify(swap,{present(stage_moved),{}, {}})==Position::Uncertain,"same-byte foreign preimage or missing retained object promoted");
    std::cout<<"PASS swap maps exact relocated prior AND after; unknown displaced inode preserved/held, missing preimage is uncertain\n";
    const Plan two{Primitive::RetainThenInstall,original,stage};const Layout gap{{},present(stage),present(original_moved)},two_after{present(stage_moved),{},present(original_moved)};
    DurableStep two_pre{Position::Before,before,true},two_gap{Position::GapRetained,gap,true},two_done{Position::After,two_after,true};
    require(decide(two,two_pre,before,active)==Next::MoveToRetentionExclusive&&decide(two,two_pre,gap,fresh)==Next::RecordObservedStepOnly&&decide(two,two_gap,gap,active)==Next::InstallExclusive,"two-step gap receipt must precede installation");
    require(decide(two,two_pre,two_after,fresh)==Next::Hold&&decide(two,two_gap,two_after,fresh)==Next::RecordObservedStepOnly&&decide(two,two_done,two_after,active)==Next::PathReadyForTerminal,"two-step protocol accepted receipt skip");
    require(classify(two,{present(foreign_new),present(stage),present(original_moved)})==Position::ConflictHeld&&decide(two,two_gap,{present(foreign_new),present(stage),present(original_moved)},fresh)==Next::Hold,"occupied gap overwrite accepted");
    std::cout<<"PASS two-move replacement requires durable gap receipt; fresh review reobserves immediate step only; competing new target freezes gap\n";
    const Plan del{Primitive::RetainDelete,original,{}};const Layout del_before{present(original),{},{}},deleted{{},{},present(original_moved)};DurableStep del_pre{Position::Before,del_before,true},del_done{Position::After,deleted,true};
    require(decide(del,del_pre,del_before,active)==Next::MoveToRetentionExclusive&&decide(del,del_pre,deleted,fresh)==Next::RecordObservedStepOnly&&decide(del,del_done,deleted,active)==Next::PathReadyForTerminal,"delete must retain actual reviewed source");
    const Layout foreign_deleted{{},{},present(foreign_moved)};require(classify(del,foreign_deleted)==Position::ConflictHeld&&decide(del,del_pre,foreign_deleted,fresh)==Next::Hold&&classify(del,{{},{},{}})==Position::Uncertain,"delete inferred from absent original or arbitrary retained object");
    require(classify(del,{present(original),{},present(foreign)})==Position::NameConflict,"retention slot collision not recognized");
    std::cout<<"PASS deletion requires retained expected inode; occupied or foreign retention hold, missing original alone never proof\n";
    // Once a step is durable, same renamed inode/hash is NOT enough. Exact
    // current stamps (incl ctime) of the recorded receipt must still match.
    Layout drift=swapped;drift.stage=present(relocated(original_moved,3));
    require(classify(swap,drift)==Position::After&&decide(swap,swap_done,drift,fresh)==Next::Hold,"logged after receipt ctime drift accepted");
    auto unsynced=two_gap;unsynced.durable_sync_receipt=false;
    require(decide(two,unsynced,gap,active)==Next::Hold&&decide(two,two_done,gap,fresh)==Next::Hold&&classify(swap,{present(stage_moved),present(stage_moved),{}})==Position::Uncertain&&classify(swap,{present(stage_moved),unproved(),{}})==Position::Uncertain,"unproved sync, backwards phase, duplicate alias or unknown slot accepted");
    const CleanupFacts authorized{true,true,true},not_terminal{false,true,true},not_scope{true,false,true};
    require(cleanup_candidate(swap,swap_done,swapped.stage,authorized)&&cleanup_candidate(del,del_done,deleted.retained,authorized)&&cleanup_candidate(two,two_done,two_after.retained,authorized)&&
        !cleanup_candidate(create,create_done,create_after.retained,authorized)&&!cleanup_candidate(swap,swap_done,drift.stage,authorized)&&!cleanup_candidate(swap,swap_done,held.stage,authorized)&&
        !cleanup_candidate(swap,swap_done,swapped.stage,not_terminal)&&!cleanup_candidate(swap,swap_done,swapped.stage,not_scope)&&!cleanup_candidate(two,two_gap,gap.retained,authorized),"cleanup candidate escaped exact durable terminal + owned retention slot");
    std::cout<<"PASS recorded-state drift, unknown/alias/sync/phase errors freeze; only exact retained object of verified terminal a cleanup candidate\n";
    return 0;
}catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}}
