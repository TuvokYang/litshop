#include "wte_generation_index.hpp"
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
        return 0;
    }catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}
}
