#include "wte_incremental_page_pack.hpp"
#include <iostream>

using namespace wte::index;
namespace {
ScopeId scope_id(std::uint8_t n){ScopeId x{};x[0]=n;return x;}
HeadEvidence evidence(U64 version,U64 inode){
    // Pure synthetic content/metadata and physical stamps. No file access.
    return {{{wte::fs::Host::Linux,{7,0},{inode,0}},version+7,0600,{1,0},{2,0}},
        wte::proof::sha256_bytes("synthetic content-"+std::to_string(version)),
        wte::proof::sha256_bytes("synthetic metadata-"+std::to_string(version))};
}
std::vector<std::pair<Key,Head>> initial(U64 count){
    std::vector<std::pair<Key,Head>> result;
    for(U64 i=1;i<=count;++i)result.push_back({i,{i,0,i,evidence(i,i)}});
    return result;
}
PrefixBinding genesis(){
    return {{ProofSubject::Study,scope_id(1),scope_id(2),scope_id(3),4,5,6},1,0,0,
        wte::proof::sha256_bytes("synthetic verified prefix genesis")};
}
PointAnchor anchor(const Pin& pin,const PrefixBinding& prefix){
    auto a=bind_point_anchor(pin,prefix);need(a.has_value(),"fixture commitment unavailable");return *a;
}
void advance_prefix(PrefixBinding& prefix,const GenerationIndex& index,U64 operation){
    ++prefix.sequence;prefix.generation=index.generation();prefix.last_operation=operation;
    prefix.prefix_digest=wte::proof::sha256_bytes(prefix.prefix_digest+"synthetic verified frame "+std::to_string(prefix.sequence));
}
struct Applied{
    Pin before,after;PointAnchor old,current;IncrementalPagePack pack;
};
Applied publish(GenerationIndex& index,PrefixBinding& prefix,ActorDraft& draft,U64 operation){
    auto before=index.pin();auto old=anchor(before,prefix);auto p=index.prepare(draft,operation);
    need(p.has_value(),"fixture reviewed preview");
    Terminal terminal{operation,p->base,p->base+1,p->original_base,p->actor,{}};
    for(const auto& d:p->changes){
        auto stamp=d.operation_after?operation*100'000+d.key:0;
        terminal.changes.push_back({d,stamp,d.operation_after?std::optional<HeadEvidence>(evidence(*d.operation_after,stamp)):std::nullopt});
    }
    need(index.publish_verified(std::move(*p),terminal),"fixture verified terminal rejected");
    advance_prefix(prefix,index,operation);auto after=index.pin();auto current=anchor(after,prefix);
    auto packed=pack_incremental_pages(before,old,after,current);need(packed.has_value(),"incremental packet unavailable");
    return {before,after,old,current,std::move(*packed)};
}
using FullPages=std::map<std::string,std::string>;
void full_pages(const Root& r,FullPages& out){
    if(!r)return;
    const auto* l=committed(r->left);const auto* rr=committed(r->right);need(l&&rr&&r->commitment.has_value(),"fixture malformed committed tree");
    auto page=encode_committed_node(r->key,r->head,*l,*rr);
    need(page&&page->commitment==*r->commitment&&out.emplace(page->commitment.digest,std::move(page->payload)).second,"fixture full walk changed commitment");
    full_pages(r->left,out);full_pages(r->right,out);
}
void compare_full(const Applied& a){
    auto v=verify_incremental_pages(a.before,a.old,a.current,a.pack);
    need(v.valid&&v.metrics.encoded_pages==a.pack.pages.size()&&v.metrics.encoded_bytes==a.pack.metrics.encoded_bytes,
        "independent packet closure verification failed");
    // Expensive full walks only in the test oracle, not exporter/verifier.
    FullPages old,expected,packed;full_pages(a.before.root,old);full_pages(a.after.root,expected);
    auto union_store=old;
    for(const auto& page:a.pack.pages){
        const auto id=page.commitment.digest;
        need(packed.emplace(id,page.canonical_payload).second,"duplicate exported page");
        const auto [it,newly]=union_store.emplace(id,page.canonical_payload);static_cast<void>(newly);
        need(it->second==page.canonical_payload,"immutable cache row overwritten");
        auto exact=expected.find(id);need(exact!=expected.end()&&exact->second==page.canonical_payload,"exported unreachable intermediate page");
    }
    std::size_t new_count=0;
    for(const auto& [id,payload]:expected){
        const auto found=union_store.find(id);need(found!=union_store.end()&&found->second==payload,"missing required new page");
        if(!old.contains(id)){++new_count;need(packed.contains(id),"new digest not exported");}
    }
    need(a.pack.pages.size()>=new_count&&a.pack.metrics.visited==a.pack.pages.size()+a.pack.shared.size(),
        "invalid page/visit counters");
    for(const auto& [id,payload]:old)need(union_store.at(id)==payload,"old pinned page changed");
}
void measured_sparse(){
    GenerationIndex index(initial(20'000),true);auto prefix=genesis();
    auto one=index.begin("single reviewed change");one.write(10'000,10'000,80'001,ChangeKind::Tracked);
    const auto allocated=index.allocated();
    auto a=publish(index,prefix,one,1);compare_full(a);
    auto v=verify_incremental_pages(a.before,a.old,a.current,a.pack);
    need(a.pack.pages.size()<=index.allocated()-allocated&&a.pack.pages.size()<32&&a.pack.metrics.visited<64&&
        a.pack.metrics.old_search_steps<2'000&&v.metrics.old_search_steps<2'000,"single change rescanned full metadata tree");
    std::cout<<"PASS 20,000 protected synthetic heads, one change: pages="<<a.pack.pages.size()
        <<", frontier="<<a.pack.shared.size()<<", visited="<<a.pack.metrics.visited<<", old search steps="<<a.pack.metrics.old_search_steps
        <<", verifier old steps="<<v.metrics.old_search_steps<<", canonical page bytes="<<a.pack.metrics.encoded_bytes<<'\n';
    auto batch=index.begin("31 reviewed changes");
    for(Key k=200;k<6'400;k+=200)batch.write(k,k,100'000+k,ChangeKind::Tracked);
    const auto before=index.allocated();auto b=publish(index,prefix,batch,2);compare_full(b);
    v=verify_incremental_pages(b.before,b.old,b.current,b.pack);
    need(batch.changes.size()==31&&b.pack.pages.size()<=index.allocated()-before&&b.pack.metrics.visited<1'000&&
        b.pack.metrics.old_search_steps<20'000&&v.metrics.old_search_steps<20'000,"bounded 31-path packet rescanned full tree");
    std::cout<<"PASS 31 changes: pages="<<b.pack.pages.size()<<", frontier="<<b.pack.shared.size()<<", visited="<<b.pack.metrics.visited
        <<", old search steps="<<b.pack.metrics.old_search_steps<<", verifier old steps="<<v.metrics.old_search_steps
        <<", canonical bytes="<<b.pack.metrics.encoded_bytes<<'\n';
    auto bad=b.pack;bad.metrics.encoded_bytes=0; // metrics are not authority
    need(verify_incremental_pages(b.before,b.old,b.current,bad).valid,"diagnostic metrics became authority");
    auto reject=[&](auto change){auto forged=b.pack;change(forged);need(!verify_incremental_pages(b.before,b.old,b.current,forged).valid,"forged incremental pack accepted");};
    reject([](auto& p){p.pages.back().canonical_payload[0]^=1;});
    reject([](auto& p){++p.pages.back().node.key;});
    reject([](auto& p){++p.pages.back().node.head.revision;});
    reject([](auto& p){++p.pages.back().node.left.height;});
    reject([](auto& p){p.pages.pop_back();});
    reject([](auto& p){p.pages.push_back(p.pages.front());});
    reject([](auto& p){std::swap(p.pages.front(),p.pages.back());});
    reject([](auto& p){p.shared.pop_back();});
    reject([](auto& p){p.shared.push_back(p.shared.front());});
    reject([](auto& p){++p.shared.front().key;});
    reject([](auto& p){std::swap(p.shared.front(),p.shared.back());});
    reject([](auto& p){p.after.prefix.scope.writer_epoch++;});
    reject([](auto& p){p.pages.resize(MAX_PACK_PAGES+1,p.pages.front());});
    auto foreign=b.current;foreign.prefix.scope.subject=scope_id(99);foreign.binding_digest=anchor_digest(foreign.prefix,foreign.root);
    need(!verify_incremental_pages(b.before,b.old,foreign,b.pack).valid&&
        !pack_incremental_pages(b.before,b.old,b.after,foreign),"cross-scope packet accepted");
    need(!verify_incremental_pages(a.before,a.old,b.current,a.pack).valid,"old packet accepted for later generation");
    GenerationIndex foreign_index(initial(20'000),true);auto foreign_pin=foreign_index.pin();
    need(!pack_incremental_pages(foreign_pin,a.old,a.after,a.current),"different in-process owner used same root as lineage");
    std::cout<<"PASS packet corruption, duplicate/reorder/limit, stale/foreign root and epoch rejected\n";
}
void rotations_and_tombstones(){
    GenerationIndex index(initial(3),true);auto prefix=genesis();U64 operation=0;bool rotated=false;
    for(Key key=4;key<=16;++key){
        auto a=index.begin("approved create");a.write(key,{},key,ChangeKind::ExplicitCreate);
        auto step=publish(index,prefix,a,++operation);compare_full(step);
        rotated|=step.before.root->key!=step.after.root->key;
    }
    need(rotated,"fixture did not exercise AVL root rotation");
    auto old=index.pin();auto old_anchor=anchor(old,prefix);auto ordinary=index.begin("ordinary generator");
    ordinary.read(1000);need(!index.prepare(ordinary,operation+1),"ordinary output created protected delta");
    // Actual owner fixture says a non-file journal frame advanced the
    // prefix. No root/operation change and no new metadata bytes.
    advance_prefix(prefix,index,operation);auto no_file=anchor(index.pin(),prefix);
    auto empty_pack=pack_incremental_pages(old,old_anchor,index.pin(),no_file);
    need(empty_pack&&empty_pack->pages.empty()&&empty_pack->metrics.encoded_bytes==0&&empty_pack->shared.size()==1&&
        verify_incremental_pages(old,old_anchor,no_file,*empty_pack).valid,"non-file prefix produced metadata pages");
    auto erase=index.begin("explicit delete");erase.write(5,5,{},ChangeKind::Tracked);
    auto deleted=publish(index,prefix,erase,++operation);compare_full(deleted);
    auto tomb=index.read(5);need(tomb&&!tomb->version&&tomb->revision==index.generation(),"lost reviewed tombstone");
    auto restore=index.begin("approved undo");restore.write(5,{},5,ChangeKind::Tracked);
    auto restored=publish(index,prefix,restore,++operation);compare_full(restored);
    need(index.read(5)->version==5&&index.read(5)->revision!=old.read(5)->revision&&
        restored.current.root!=old_anchor.root&&!verify_incremental_pages(deleted.before,deleted.old,restored.current,deleted.pack).valid,
        "same-version ABA treated as old root");
    need(index.retained_history().contains(5),"immutable historical version ref lost");
    std::cout<<"PASS moved AVL subtrees/ordinary no-file frame/tombstone/reversal, original history remains pinned\n";
}
}
int main(){
    try{measured_sparse();rotations_and_tombstones();return 0;}
    catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}
}
