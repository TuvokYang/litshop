#include "wte_generation_checkpoint.hpp"
#include <iostream>

using namespace wte::index;
// In-memory terminal stand-in for the existing durable WTE journal. No
// journal is implemented here. Actual publication in product must use
// the same verified PREPARED/COMMITTED receipt, never caller-created data.
Terminal confirmed_terminal(const Preview& p){
    Terminal t{p.operation,p.base,p.base+1,p.original_base,p.actor,{}};
    for(const auto& delta:p.changes)t.changes.push_back({delta,delta.operation_after?100'000+t.generation*30'000+delta.key:0});
    return t;
}

ScopeId scope_id(std::uint8_t n){ScopeId x{};x[0]=n;return x;}
HeadEvidence full_evidence(U64 version,U64 inode){
    // Synthetic fixed content+metadata by immutable version ID, with
    // separate per-object native identity/full stamp witness.
    return {{{wte::fs::Host::Linux,{7,0},{inode,0}},version+7,0600,{1,0},{2,0}},
        wte::proof::sha256_bytes("content-"+std::to_string(version)),
        wte::proof::sha256_bytes("metadata-"+std::to_string(version))};
}
Terminal full_terminal(const Preview& p){
    auto t=confirmed_terminal(p);
    for(auto& c:t.changes)if(c.delta.operation_after)c.evidence=full_evidence(*c.delta.operation_after,c.actual_stamp);
    return t;
}
void committed_point_proofs(){
    std::vector<std::pair<Key,Head>> initial;
    for(U64 n=1;n<=20'000;++n){Key key=2*n;initial.push_back({key,{key,0,key,full_evidence(key,key)}});}
    GenerationIndex index(initial,true);
    need(index.commitment_hashes()==20'000&&index.allocated()==20'000,"committed initial root must hash each node once");
    ProofScope scope{ProofSubject::Study,scope_id(1),scope_id(2),scope_id(3),7,8,9};
    PrefixBinding prefix{scope,1,0,0,wte::proof::sha256_bytes("verified synthetic genesis prefix")};
    GenerationIndex empty_index({},true);
    auto empty_pin=empty_index.pin();auto empty_anchor=bind_point_anchor(empty_pin,prefix);
    auto empty_path=empty_anchor?prove_point(empty_pin,*empty_anchor,1):std::nullopt;
    need(empty_anchor&&empty_path&&empty_path->nodes.empty()&&verify_point(*empty_anchor,1,*empty_path).valid&&
        !verify_point(*empty_anchor,1,*empty_path).head,"committed empty root absence");
    GenerationIndex legacy({{1,{1,0,1}}});
    need(!bind_point_anchor(legacy.pin(),prefix),"opaque legacy head made proof anchor");
    auto initial_pin=index.pin();auto anchor=bind_point_anchor(initial_pin,prefix);
    need(anchor&&anchor->root.count==20'000,"root commitment unavailable");
    auto actor=index.begin("actor-a"),stale=index.begin("stale-actor");
    auto generator=index.begin("ordinary-generator");generator.read(40'001);
    need(index.commitment_hashes()==20'000&&index.allocated()==20'000&&!index.prepare(generator,1),"Begin or ordinary output changed proof root");
    const auto key=20'000ULL;auto p=prove_point(initial_pin,*anchor,key);
    need(p&&p->nodes.size()<=anchor->root.height,"bounded point path");
    auto v=verify_point(*anchor,key,*p);
    need(v.valid&&v.head==initial_pin.read(key)&&v.head&&v.head->evidence,"full present point proof");
    auto absent=prove_point(initial_pin,*anchor,key+1);
    need(absent&&verify_point(*anchor,key+1,*absent).valid&&!verify_point(*anchor,key+1,*absent).head&&
        !verify_point(*anchor,key,*absent).valid&&!prove_point(initial_pin,*anchor,0),"logical ledger absence distinct from key mismatch");
    auto reject_tamper=[&](auto change){
        auto bad=*p;change(bad);need(!verify_point(*anchor,key,bad).valid,"tampered point proof accepted");
    };
    reject_tamper([](PointProof& q){q.nodes.back().head.version=999'999;});
    reject_tamper([](PointProof& q){q.nodes.back().head.revision=1;});
    reject_tamper([](PointProof& q){++q.nodes.back().head.stamp;});
    reject_tamper([](PointProof& q){q.nodes.back().head.evidence->content_sha256=wte::proof::sha256_bytes("changed content");});
    reject_tamper([](PointProof& q){q.nodes.back().head.evidence->metadata_sha256=wte::proof::sha256_bytes("changed metadata");});
    reject_tamper([](PointProof& q){++q.nodes.back().head.evidence->physical.id.object[1];});
    reject_tamper([](PointProof& q){++q.nodes.back().head.evidence->physical.mode_or_attributes;});
    reject_tamper([](PointProof& q){++q.nodes.back().head.evidence->physical.bytes;});
    reject_tamper([](PointProof& q){++q.nodes.back().head.evidence->physical.modified[1];});
    reject_tamper([](PointProof& q){++q.nodes.back().head.evidence->physical.changed[1];});
    reject_tamper([](PointProof& q){++q.nodes.front().left.count;});
    reject_tamper([](PointProof& q){q.nodes.front().right.digest=wte::proof::sha256_bytes("changed child");});
    reject_tamper([](PointProof& q){++q.nodes.front().right.height;});
    reject_tamper([](PointProof& q){++q.nodes.back().key;});
    reject_tamper([](PointProof& q){q.nodes.pop_back();});
    reject_tamper([](PointProof& q){q.nodes.push_back(q.nodes.back());});
    auto foreign_prefix=prefix;foreign_prefix.scope.subject=scope_id(4);
    auto foreign=bind_point_anchor(initial_pin,foreign_prefix);
    need(foreign&&foreign->root==anchor->root&&!verify_point(*foreign,key,*p).valid,"foreign scope accepted with equal root");
    foreign_prefix=prefix;foreign_prefix.scope.writer_epoch++;
    foreign=bind_point_anchor(initial_pin,foreign_prefix);
    need(foreign&&!verify_point(*foreign,key,*p).valid,"stale writer epoch");
    auto later_prefix=prefix;++later_prefix.sequence;later_prefix.prefix_digest=wte::proof::sha256_bytes("synthetic no-file-effect event");
    auto later=bind_point_anchor(initial_pin,later_prefix);
    need(later&&later->root==anchor->root&&!verify_point(*later,key,*p).valid,"same generation/different journal prefix");
    auto forged_anchor=*anchor;forged_anchor.prefix=foreign_prefix;
    need(!valid_anchor(forged_anchor),"root label altered without exact anchor binding");
    // Legacy v1 checkpoint cannot silently lose full-head commitments.
    bool denied=false;
    try{static_cast<void>(CheckpointCodec::encode(index,{"journal",prefix.prefix_digest,"",1,0,0}));}
    catch(const std::exception&){denied=true;}
    need(denied,"legacy checkpoint stripped proof head fields");
    std::cout<<"PASS bounded point membership/absence; full native stamp/content/metadata, child/key/shape, scope/epoch/prefix tamper denied; legacy cache held\n";

    U64 serial=0;std::vector<Terminal> journal;
    auto publish=[&](ActorDraft& draft){
        auto p=index.prepare(draft,++serial);need(p.has_value(),"proof fixture prepare");
        auto t=full_terminal(*p);need(index.publish_verified(std::move(*p),t),"proof fixture terminal");
        journal.push_back(std::move(t));
        prefix.sequence++;prefix.generation=index.generation();prefix.last_operation=serial;
        // Synthetic independently verified frame-prefix witness ONLY.
        prefix.prefix_digest=wte::proof::sha256_bytes(prefix.prefix_digest+"fixture-terminal-"+std::to_string(serial));
    };
    actor.write(key,key,90'001,ChangeKind::Tracked);stale.write(key,key,90'002,ChangeKind::Tracked);
    auto preview=index.prepare(actor,1);need(preview.has_value(),"full proof initial preview");
    auto missing=full_terminal(*preview);missing.changes[0].evidence.reset();
    need(!index.publish_verified(std::move(*preview),missing)&&index.generation()==0&&index.commitment_hashes()==20'000,"missing physical witness committed");
    auto before_hashes=index.commitment_hashes(),before_nodes=index.allocated();
    publish(actor);auto one=index.commitment_hashes()-before_hashes;
    need(one==index.allocated()-before_nodes&&one<=2*index.root_height()&&index.read(key)->version==90'001,"one touched path did not hash incrementally");
    auto fresh_anchor=bind_point_anchor(index.pin(),prefix);
    need(fresh_anchor&&fresh_anchor->root!=anchor->root&&!verify_point(*fresh_anchor,key,*p).valid&&verify_point(*anchor,key,*p).valid,"old snapshot mislabeled current");
    auto aba=index.begin("reviewed reverse");aba.write(key,90'001,key,ChangeKind::Tracked);publish(aba);
    need(index.read(key)->version==key&&index.read(key)->revision!=initial_pin.read(key)->revision&&!index.prepare(stale,serial+1),"same version ABA accepted");
    auto batch=index.begin("batch");for(Key k=200;k<6400;k+=200)batch.write(k,k,100'000+k,ChangeKind::Tracked);
    before_hashes=index.commitment_hashes();before_nodes=index.allocated();publish(batch);
    auto many=index.commitment_hashes()-before_hashes;
    need(batch.changes.size()==31&&many==index.allocated()-before_nodes&&many<=31*2*index.root_height(),"31-key update rehashed untouched nodes");
    auto erase=index.begin("delete");erase.write(key,key,{},ChangeKind::Tracked);publish(erase);
    auto final_pin=index.pin();auto final_anchor=bind_point_anchor(final_pin,prefix);need(final_anchor.has_value(),"final anchor");
    auto tomb=prove_point(final_pin,*final_anchor,key);need(tomb.has_value(),"tombstone proof");
    auto verified=verify_point(*final_anchor,key,*tomb);
    need(verified.valid&&verified.head&&!verified.head->version&&verified.head->revision==index.generation()&&!verified.head->evidence,
        "tombstone conflated with no ledger entry");
    auto still_absent=prove_point(final_pin,*final_anchor,key+1);
    need(still_absent&&verify_point(*final_anchor,key+1,*still_absent).valid&&!verify_point(*final_anchor,key+1,*still_absent).head,
        "untracked ordinary output became ledger entry");
    GenerationIndex rebuilt(initial,true);
    for(const auto& terminal:journal)need(rebuilt.replay_terminal(terminal),"proof root verified terminal rebuild");
    auto rebuilt_anchor=bind_point_anchor(rebuilt.pin(),prefix);
    need(rebuilt_anchor==final_anchor&&rebuilt.retained_history()==index.retained_history()&&
        verify_point(*rebuilt_anchor,key,*tomb).valid,"same-authority deterministic proof rebuild");
    std::cout<<"PASS 20,000 committed heads; one-key hashes="<<one<<"; 31-key hashes="<<many
        <<"; same-version ABA/tombstone, ordinary output exclusion and exact root replay\n";
}
int main(){
    try{
        std::vector<std::pair<Key,Head>> initial;
        for(U64 i=1;i<=20'000;++i)initial.push_back({i,{i,0,i}});
        GenerationIndex index(initial);
        need(index.live()==20'000&&index.allocated()==20'000&&index.root_height()<=16,"initial balanced index");
        std::vector<Terminal> journal; // saved fixture terminal records; no persistent alternate log
        U64 serial=0;
        auto commit=[&](ActorDraft& actor){
            auto p=index.prepare(actor,++serial);need(p.has_value(),"expected reviewed metadata proposal");
            auto terminal=confirmed_terminal(*p);
            need(index.publish_verified(std::move(*p),terminal),"verified terminal projection");
            journal.push_back(std::move(terminal));
        };
        auto a=index.begin("executor-a"),b=index.begin("executor-b"),same=index.begin("same-path"),reader=index.begin("read-dependent");
        auto stale_native=index.begin("unknown-native");stale_native.unknown_dependency();
        need(index.allocated()==20'000&&index.lookups()==0,"Begin copied or scanned baseline");
        a.write(10'000,10'000,21'001,ChangeKind::Tracked);
        b.write(19'999,19'999,21'002,ChangeKind::Tracked);
        same.write(10'000,10'000,21'003,ChangeKind::Tracked);
        reader.read(10'000);reader.write(5,5,21'004,ChangeKind::Tracked);
        stale_native.write(19'998,19'998,21'005,ChangeKind::Tracked);
        auto stale_existing=index.begin("old-existing-review");
        stale_existing.write(140'000,30'100,30'101,ChangeKind::ReviewedExisting);
        auto before_nodes=index.allocated();
        auto p=index.prepare(a,++serial);need(p&&index.allocated()==before_nodes&&index.generation()==0,"prepare published index");
        auto t=confirmed_terminal(*p);auto bad=t;bad.changes[0].delta.operation_after=999'999;
        auto wrong=index.prepare(a,serial);need(wrong&&!index.publish_verified(std::move(*wrong),bad)&&index.generation()==0,"different terminal accepted");
        need(index.publish_verified(std::move(*p),t),"first exact terminal");
        journal.push_back(std::move(t));
        auto copied=index.allocated()-before_nodes;
        need(copied<=2*index.root_height()&&copied<32&&index.read(10'000)->version==21'001&&a.base.read(10'000)->version==10'000,"one-key index path-copy");
        std::cout<<"PASS 20,000 keys; Begin allocations/lookups=0; one-key copy nodes="<<copied<<" height="<<index.root_height()<<'\n';
        commit(b); // disjoint stale actor, actual original_base preserved
        need(journal.back().original_base==0&&journal.back().base==1&&index.read(19'999)->version==21'002,"disjoint rebase");
        need(!index.prepare(same,++serial)&&!index.prepare(reader,++serial)&&!index.prepare(stale_native,++serial)&&!index.prepare(stale_existing,++serial),"same/read/unknown-dependency/existing conflict");
        auto aba=index.begin("reversal");aba.write(10'000,21'001,10'000,ChangeKind::Tracked);commit(aba);
        need(index.read(10'000)->version==same.base.read(10'000)->version&&index.read(10'000)->revision!=same.base.read(10'000)->revision&&
            !index.prepare(same,++serial),"ABA version restored but old revision accepted");
        std::cout<<"PASS disjoint reviewed merge, exact same/read/ABA and unknown-native/stale-existing conflicts\n";

        auto ordinary=index.begin("generator");ordinary.read(150'000);
        auto gen=index.generation();auto n=index.allocated();
        need(!ordinary.base.read(150'000)&&!index.prepare(ordinary,++serial)&&index.generation()==gen&&index.allocated()==n,
            "ordinary generated output entered metadata index");
        // Previously ordinary result exists outside the protected index.
        // Explicit later edit uses the actual PreparedExisting before ref;
        // the index does not claim this was an earlier creation.
        auto adopt=index.begin("explicit-later-edit");adopt.write(150'000,30'001,30'002,ChangeKind::ReviewedExisting);commit(adopt);
        need(index.read(150'000)&&index.read(150'000)->version==30'002&&!ordinary.base.read(150'000)
            &&index.retained_history().contains(30'001)&&index.retained_history().contains(30'002),"existing output before/after not retained");
        auto erase=index.begin("explicit-delete");erase.write(150'000,30'002,{},ChangeKind::Tracked);commit(erase);
        need(index.read(150'000)&&!index.read(150'000)->version&&index.read(150'000)->revision==index.generation(),"missing tombstone lost revision");
        auto restore=index.begin("undo");restore.write(150'000,{},30'002,ChangeKind::Tracked);commit(restore);
        need(index.read(150'000)->version==30'002,"restore same operation projection");
        std::cout<<"PASS ordinary output stays untracked until exact later change, before refs, tombstone and reversal retained\n";

        // Check structural invariants after insertions across leaf boundaries,
        // not only an existing point update. No full-tree check in normal path.
        for(Key k: {20'001,20'002,20'003,20'004,20'005,40'000}){
            auto create=index.begin("typed-create");create.write(k,{},60'000+k,ChangeKind::ExplicitCreate);
            auto start=index.allocated();commit(create);need(index.allocated()-start<=4*index.root_height(),"insert path copied full index");
        }
        auto batch=index.begin("normalized multi-path operation");
        for(U64 k=100;k<3200;k+=100)batch.write(k,k,90'000+k,ChangeKind::Tracked);
        const auto batch_count=batch.changes.size();const auto batch_before=index.allocated();auto batch_generation=index.generation();
        commit(batch);
        auto batch_copies=index.allocated()-batch_before;
        need(batch_count==31&&batch_copies<=batch_count*2*index.root_height()&&index.generation()==batch_generation+1
            &&index.read(3000)->version==93'000&&index.read(3010)->version==3010,"multi-key path-copy or operation generation");
        std::cout<<"PASS "<<batch_count<<" touched keys copied nodes="<<batch_copies<<" in one terminal generation\n";
        auto verify=[&](auto&& self,const Root& r)->unsigned{
            if(!r)return 0;
            auto left=self(self,r->left),right=self(self,r->right);
            need(r->height==1+std::max(left,right)&&left<=right+1&&right<=left+1,"unbalanced persistent index");
            need((!r->left||r->left->key<r->key)&&(!r->right||r->right->key>r->key),"invalid key order");return r->height;
        };
        need(verify(verify,index.pin().root)<=17,"tree height growth");

        // Reachability check is explicit and deduplicates shared immutable
        // nodes. Historic version refs survive even after old root pins drop.
        std::set<U64> known{10'000,21'001,21'002,30'001,30'002,80'001,99'900,99'901,99'902,99'903};
        auto gc=index.inspect_gc({a.base,b.base,same.base},{99'900},{99'901},known,{99'903,99'904});
        need(gc.collectable==std::set<U64>{99'902}&&gc.held_unknown==std::set<U64>{99'903,99'904}&&
            gc.visited_nodes<21'024&&index.retained_history().contains(21'001),"GC lost history/pending/active/unknown");
        U64 before_release=index.live();a.base={};b.base={};same.base={};reader.base={};stale_native.base={};
        aba.base={};ordinary.base={};adopt.base={};erase.base={};restore.base={};stale_existing.base={};batch.base={};
        auto after_release=index.live();
        need(after_release==20'007&&after_release<before_release&&index.retained_history().contains(21'001),"old index nodes not released or historical bytes lost");
        std::cout<<"PASS GC deduplicated root pins, released "<<before_release-after_release<<" obsolete index nodes; only unreferenced known draft collectable\n";

        GenerationIndex rebuilt(initial);
        for(const auto& terminal:journal)need(rebuilt.replay_terminal(terminal),"verified terminal replay");
        need(rebuilt.generation()==index.generation()&&rebuilt.read(150'000)==index.read(150'000)&&
            rebuilt.read(10'000)==index.read(10'000)&&rebuilt.retained_history()==index.retained_history()&&
            !rebuilt.replay_terminal(journal.front()),"rebuild or stale terminal replay");
        need(!rebuilt.prepare(index.begin("foreign-owner"),serial+1),"foreign actor root accepted");
        std::cout<<"PASS rebuild derived index from same terminal deltas; replay rejected, no alternate journal\n";
        committed_point_proofs();
        return 0;
    }catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}
}
