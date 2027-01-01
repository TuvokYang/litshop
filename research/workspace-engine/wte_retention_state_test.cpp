// Pure research mapping of proposed retention layouts into a single pending
// operation. NO filesystem, journal implementation, authority, or syscall.
// Booleans are synthetic test inputs for future host/receipt proofs, never an
// authorization API. The actual Engine publisher is deliberately unchanged.
#include "wte_retention_layout.hpp"
#include "wte_sha256.hpp"
#include <iostream>
#include <vector>

namespace {
using namespace wte::fs;
using namespace wte::retention;
void require(bool b,const char* what){if(!b)throw std::runtime_error(what);}
Object object(U64 inode,std::string_view bytes,U64 ctime=1){return {{{Host::Linux,{7,0},{inode,0}},bytes.size(),0600,{1,0},{static_cast<std::int64_t>(ctime),0}},wte::proof::sha256_bytes(bytes),wte::proof::sha256_bytes("synthetic ordinary metadata")};}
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
    Layout untouched_drift=two_after;untouched_drift.retained=present(relocated(original_moved,3));
    require(classify(two,untouched_drift)==Position::After&&decide(two,two_gap,untouched_drift,fresh)==Next::Hold,"untouched durable gap retention stamp drift accepted");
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
    // Same content and exact native stamp do not prove metadata; separate
    // supported metadata digest is necessary both before and after moves.
    auto stage_metadata=stage;stage_metadata.metadata_hash=wte::proof::sha256_bytes("changed metadata");
    auto moved_metadata=relocated(stage_metadata,2);
    auto retained_metadata=original_moved;retained_metadata.metadata_hash=stage_metadata.metadata_hash;
    const Plan metadata_create{Primitive::InstallAbsent,{},stage};
    require(decide(metadata_create,create_pre,{present(moved_metadata),{},{}},fresh)==Next::Hold&&
        classify(metadata_create,{present(moved_metadata),{},{}})!=Position::After,
        "same bytes/stamp but changed stage metadata accepted");
    require(decide(two,two_gap,{present(stage_moved),{},present(retained_metadata)},fresh)==Next::Hold&&
        decide(two,two_done,{present(stage_moved),{},present(retained_metadata)},active)==Next::Hold&&
        !cleanup_candidate(two,two_done,present(retained_metadata),authorized),"retained metadata drift accepted");
    auto empty_metadata=stage;empty_metadata.metadata_hash.clear();
    auto zero_metadata=stage;zero_metadata.metadata_hash=std::string(64,'0');
    require(!valid(empty_metadata)&&!valid(zero_metadata)&&classify(create,{{},present(empty_metadata),{}})==Position::Uncertain,
        "absent/zero metadata digest accepted");
    std::cout<<"PASS separate metadata proof required at before/after/gap and cleanup despite equal bytes and native stamps\n";
    return 0;
}catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}}
