#include "wte_dependency_topology.hpp"
#include <iostream>
#include <limits>

using namespace wte::dependency;
void require(bool value,const char* message){if(!value)throw std::runtime_error(message);}
Node dir(Id id,std::optional<Id> parent){return {id,parent,Kind::Directory,std::nullopt,0,true};}
Node file(Id id,Id parent){return {id,parent,Kind::Regular,std::nullopt,1,true};}
Node link(Id id,Id parent,Id target){return {id,parent,Kind::ResolvedLink,target,1,true};}
int main(){
    try{
        // Sibling package directory aliases and a vetted .bin->ordinary
        // entry are logical topology only. No paths/files are touched.
        std::vector<Node> tree{dir(1,{}),dir(2,1),dir(3,1),file(4,3),link(5,2,3),link(6,2,4)};
        const auto valid=validate(tree,true);
        require(valid.valid()&&valid.directories==3&&valid.regular_files==1&&valid.directory_aliases==1&&valid.file_aliases==1,
            "complete ordinary tree/link topology");
        auto cycle=tree;cycle.push_back(link(7,3,2));
        require(validate(cycle,true).failure==Failure::AliasCycle,"mutual sibling directory alias traverses cycle");
        cycle=tree;cycle.push_back(link(7,3,1));
        require(validate(cycle,true).failure==Failure::AliasCycle,"ancestor directory cycle");
        auto ordinary=tree;ordinary[1].parent=3;ordinary[2].parent=2;
        require(validate(ordinary,true).failure==Failure::OrdinaryCycle,"ordinary parent cycle");
        std::cout<<"PASS ordinary closure, internal aliases, mutual/ancestor traversal cycles denied\n";

        auto broken=tree;broken[4].target=999;
        require(validate(broken,true).failure==Failure::DanglingTarget,"missing target");
        broken=tree;broken[4].target=6;
        require(validate(broken,true).failure==Failure::DanglingTarget,"link-to-link target");
        broken=tree;broken[3].parent=6;
        require(validate(broken,true).failure==Failure::InvalidParent,"link as ordinary parent");
        broken=tree;broken[3].links=2;
        require(validate(broken,true).failure==Failure::UnsafeEntry,"hardlink alias leakage");
        broken=tree;broken[4].links=2;
        require(validate(broken,true).failure==Failure::UnsafeEntry,"hardlinked link metadata");
        broken=tree;broken[3].kind=Kind::HardLinked;
        require(validate(broken,true).failure==Failure::UnsafeEntry,"hardlink repair record");
        broken=tree;broken[4].kind=Kind::UnresolvedLink;
        require(validate(broken,true).failure==Failure::UnsafeEntry,"unresolved external repair record");
        broken=tree;broken[4].source_verified=false;
        require(validate(broken,true).failure==Failure::UnsafeEntry,"unproved source");
        broken=tree;broken[4].id=4;
        require(validate(broken,true).failure==Failure::Duplicate,"duplicate exact ID");
        require(validate(tree,false).failure==Failure::Incomplete&&validate(tree,true,5).failure==Failure::Incomplete,"partial or overbudget inventory");
        std::cout<<"PASS dangling/external/hardlinks/duplicate/unverified/partial topology refused\n";

        HostFacts facts{true,true,true,false,false,false,false,false,false};
        require(candidate(ViewMode::TypedLogical,valid,facts)==Candidate::SharedVersionIndex,"host logical immutable index");
        require(candidate(ViewMode::NativeReadOnlyLower,valid,facts)==Candidate::Unavailable,"topology must not imply native access");
        facts.native_backend_admitted=true;facts.readonly_projection_proved=true;
        require(candidate(ViewMode::NativeReadOnlyLower,valid,facts)==Candidate::Unavailable,"read-only view still has writable alias/FD");
        facts.no_writable_alias_or_handle=true;
        require(candidate(ViewMode::NativeReadOnlyLower,valid,facts)==Candidate::Unavailable,"unproved complete private namespace");
        facts.complete_private_namespace=true;
        require(candidate(ViewMode::NativeReadOnlyLower,valid,facts)==Candidate::SharedReadOnlyProjection,"necessary read-only proofs");
        facts.independent_materialization_proved=true;
        require(candidate(ViewMode::NativePrivateMutable,valid,facts)==Candidate::Unavailable,"copy does not prove mutable alias semantics");
        facts.mutable_link_semantics_proved=true;
        require(candidate(ViewMode::NativePrivateMutable,valid,facts)==Candidate::IndependentCopyOrClone,"only accepted private semantics");
        facts.immutable_host_store=false;
        require(candidate(ViewMode::TypedLogical,valid,facts)==Candidate::Unavailable&&
            candidate(ViewMode::NativeReadOnlyLower,valid,facts)==Candidate::Unavailable,"mutable lower is never shared");
        std::cout<<"PASS cross-backend policy requires independent immutable lower, native confinement and alias semantics\n";

        // Deep graph bounded iterative proof; no recursion or filesystem
        // work. Reverse-order IDs demonstrate no parent ordering assumption.
        std::vector<Node> deep;deep.reserve(20001);
        for(Id i=20000;i>0;--i)deep.push_back(dir(i,i==1?std::optional<Id>{}:std::optional<Id>{i-1}));
        require(validate(deep,true).valid(),"deep ordinary iterative closure");
        deep.push_back(link(20001,20000,1));
        require(validate(deep,true).failure==Failure::AliasCycle,"deep back edge cycle");
        std::cout<<"PASS iterative 20,000-directory topology validation and back-edge rejection\n";

        // Exact visit count: root, two ordinary child dirs, one alias
        // occurrence of the directory target; its ordinary file is seen
        // twice, plus a direct file alias. Raw tree has only six nodes.
        require(valid.expanded==Expansion{4,3},"projected visits, not unique entry count");
        const auto exact_budget=validate(tree,true,6,7);
        require(exact_budget.valid()&&exact_budget.expanded==Expansion{4,3},"exact maximum is inclusive");
        const auto too_many=validate(tree,true,6,6);
        require(too_many.valid()&&!too_many.expanded,"finite index does not prove bounded expansion");
        require(validate(tree,true,6,0).valid()&&!validate(tree,true,6,0).expanded,"zero visit budget");
        require(!validate(tree,false).expanded&&!validate(cycle,true).expanded,"invalid topology has no forecast");
        facts.immutable_host_store=true;
        require(candidate(ViewMode::TypedLogical,too_many,facts)==Candidate::SharedVersionIndex,
            "finite immutable typed index does not require path expansion");
        require(candidate(ViewMode::NativeReadOnlyLower,too_many,facts)==Candidate::Unavailable&&
            candidate(ViewMode::NativePrivateMutable,too_many,facts)==Candidate::Unavailable,
            "native plans held even with otherwise complete synthetic host facts");
        std::cout<<"PASS exact logical expansion count, inclusive/zero bound and typed vs native gates\n";

        // An acyclic chain with two additional alias entries per ordinary
        // edge produces 3^depth path visits. Four dirs have exactly 40
        // directory occurrences and 27 file occurrences, without copying
        // one physical object. The input remains a small verified graph.
        auto fanout=[](Id n){
            std::vector<Node> nodes;
            nodes.push_back(file(3*n,n));
            for(Id j=n;j>1;--j){
                nodes.push_back(dir(j,j-1));
                nodes.push_back(link(n+2*(j-2)+1,j-1,j));
                nodes.push_back(link(n+2*(j-2)+2,j-1,j));
            }
            nodes.push_back(dir(1,{}));
            return nodes;
        };
        const auto small=fanout(4);
        require(validate(small,true,small.size(),67).expanded==Expansion{40,27},"parallel alias edges counted independently");
        require(!validate(small,true,small.size(),66).expanded,"one-entry-over-budget");
        const auto giant=fanout(70);
        const auto huge=validate(giant,true);
        require(huge.valid()&&huge.directories==70&&huge.regular_files==1&&huge.directory_aliases==138&&!huge.expanded,
            "finite acyclic directory graph exponential expansion held");
        // 3^69 exceeds both 32- and 64-bit size_t. No overflow or
        // truncation even with the largest representable caller budget.
        const auto maximum=validate(giant,true,giant.size(),std::numeric_limits<std::size_t>::max());
        require(maximum.valid()&&!maximum.expanded,"size_t maximum arithmetic cannot wrap into accepted forecast");
        // The deep ordinary tree is still cheap to forecast, while a
        // cycle always refuses before any count is usable.
        deep.pop_back();
        require(validate(deep,true).expanded==Expansion{20000,0},"20k iterative expansion no stack recursion");
        std::cout<<"PASS exponential but acyclic alias fanout bounded without enumeration or integer overflow\n";
        return 0;
    }catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}
}
