#pragma once
// Research only: a necessary topology proof, not path discovery, admission,
// a filesystem backend or a grant. Input IDs identify the already validated
// ordinary entries/portable link observations of one frozen selected tree.
// Never infer an actual link target from a model-provided path.
#include <cstdint>
#include <map>
#include <optional>
#include <stdexcept>
#include <vector>

namespace wte::dependency {
using Id=std::uint32_t;
enum class Kind { Directory,Regular,ResolvedLink,UnresolvedLink,HardLinked,Unsafe };
struct Node {
    Id id;
    std::optional<Id> parent; // only the one root has no ordinary parent
    Kind kind;
    std::optional<Id> target; // only a reviewed internal ResolvedLink
    std::uint32_t links{}; // actual non-directory link count; directories not single-link
    bool source_verified{}; // prior no-follow authority/identity checks, not admission
};
enum class Failure { None,Incomplete,InvalidRoot,Duplicate,InvalidParent,UnsafeEntry,DanglingTarget,OrdinaryCycle,AliasCycle };
// A projected path visit counts the alias root once, with its target's
// descendants underneath it. This is logical recursive traversal work;
// unique validated nodes remain the source of truth for shared storage.
struct Expansion {
    std::size_t directory_visits{},file_visits{};
    bool operator==(const Expansion&)const=default;
};
struct Report {
    Failure failure=Failure::None;
    std::size_t directories{},regular_files{},file_aliases{},directory_aliases{};
    // Absent means invalid or the exact expansion exceeded its independent
    // entry budget. It does not invalidate a finite immutable typed graph;
    // never substitute the number of distinct nodes for this visit count.
    std::optional<Expansion> expanded;
    bool valid()const{return failure==Failure::None;}
};

/// Exact selected topology must be complete. Directory graph contains both
/// ordinary parent->child edges and link-parent->target-directory edges.
/// A sibling directory pair can create a traversal cycle even though each
/// link target is ordinary and neither is its own ancestor. Iterative Kahn
/// traversal (no recursion) checks the full graph, not each link in isolation.
inline Report validate(const std::vector<Node>& nodes,bool complete,
                       std::size_t limit=1'000'000,std::size_t expansion_limit=1'000'000){
    Report report;
    auto fail=[&](Failure value){report.failure=value;return report;};
    if(!complete||nodes.empty()||nodes.size()>limit)return fail(Failure::Incomplete);
    std::map<Id,std::size_t> index;
    std::optional<std::size_t> root;
    for(std::size_t i=0;i<nodes.size();++i){
        const auto& n=nodes[i];
        if(!index.emplace(n.id,i).second)return fail(Failure::Duplicate);
        if(!n.parent){
            if(root||n.kind!=Kind::Directory)return fail(Failure::InvalidRoot);
            root=i;
        }
        if(!n.source_verified)return fail(Failure::UnsafeEntry);
        if(n.kind==Kind::Directory){if(n.target)return fail(Failure::UnsafeEntry);++report.directories;}
        else if(n.kind==Kind::Regular){if(n.links!=1||n.target)return fail(Failure::UnsafeEntry);++report.regular_files;}
        else if(n.kind==Kind::ResolvedLink){if(n.links!=1)return fail(Failure::UnsafeEntry);if(!n.target||!n.parent)return fail(Failure::DanglingTarget);}
        else return fail(Failure::UnsafeEntry); // unresolved, hardlinked and unsupported types
    }
    if(!root)return fail(Failure::InvalidRoot);
    std::vector<std::vector<std::size_t>> edges(nodes.size());
    std::vector<std::size_t> degrees(nodes.size()),leaves(nodes.size());
    std::vector<std::pair<std::size_t,std::size_t>> aliases;
    auto add=[&](std::size_t source,std::size_t target){edges[source].push_back(target);++degrees[target];};
    for(std::size_t i=0;i<nodes.size();++i){
        const auto& n=nodes[i];
        if(!n.parent)continue;
        auto parent=index.find(*n.parent);
        if(parent==index.end()||nodes[parent->second].kind!=Kind::Directory)return fail(Failure::InvalidParent);
        if(n.kind==Kind::Directory)add(parent->second,i);
        if(n.kind==Kind::Regular)++leaves[parent->second];
        if(n.kind==Kind::ResolvedLink){
            auto found=index.find(*n.target);
            if(found==index.end())return fail(Failure::DanglingTarget);
            auto target=found->second;
            if(nodes[target].kind==Kind::Directory){aliases.emplace_back(parent->second,target);++report.directory_aliases;}
            else if(nodes[target].kind==Kind::Regular){++report.file_aliases;++leaves[parent->second];}
            else return fail(Failure::DanglingTarget); // never follow a link-to-link chain
        }
    }
    auto order=[&](){
        auto incoming=degrees;
        std::vector<std::size_t> ready;ready.reserve(report.directories);
        for(std::size_t i=0;i<nodes.size();++i)
            if(nodes[i].kind==Kind::Directory&&incoming[i]==0)ready.push_back(i);
        for(std::size_t p=0;p<ready.size();++p)
            for(auto target:edges[ready[p]])if(--incoming[target]==0)ready.push_back(target);
        return ready;
    };
    // Every ordinary directory except the unique root has one directory
    // parent. Acyclic therefore proves the entire ordinary tree is connected.
    if(order().size()!=report.directories)return fail(Failure::OrdinaryCycle);
    for(auto [parent,target]:aliases)add(parent,target);
    const auto sorted=order();
    if(sorted.size()!=report.directories)return fail(Failure::AliasCycle);

    // Reverse topological DP: each distinct directory is visited once here,
    // but each incoming directory entry contributes its complete projected
    // subtree. Parallel ordinary/alias edges MUST NOT be deduplicated.
    // A finite DAG can have exponentially many logical paths. Missing
    // counts propagate to root, without enumerating paths or computing
    // limit+1 (which may overflow SIZE_MAX). Sum invariants are <= limit.
    std::vector<std::optional<Expansion>> visits(nodes.size());
    for(auto it=sorted.rbegin();it!=sorted.rend();++it){
        const auto dir=*it;
        if(leaves[dir]>=expansion_limit)continue; // one directory plus leaves
        Expansion total{1,leaves[dir]};
        bool within=true;
        for(const auto child:edges[dir]){
            const auto& count=visits[child];
            if(!count||count->directory_visits+count->file_visits>
                expansion_limit-(total.directory_visits+total.file_visits)){
                within=false;
                break;
            }
            total.directory_visits+=count->directory_visits;
            total.file_visits+=count->file_visits;
        }
        if(within)visits[dir]=total;
    }
    report.expanded=visits[*root];
    return report;
}

/// Informational choice for a proposed materialization, not admission. A
/// native plan cannot pass based on topology alone or a read-only chmod:
/// host immutable storage, whole execution-tree boundary and no writable
/// aliases/open handles from the source are separate required capabilities.
enum class ViewMode { TypedLogical,NativeReadOnlyLower,NativePrivateMutable };
enum class Candidate { Unavailable,SharedVersionIndex,SharedReadOnlyProjection,IndependentCopyOrClone };
struct HostFacts {
    bool frozen_generation{},immutable_host_store{},portable_topology_proved{};
    bool native_backend_admitted{},readonly_projection_proved{},no_writable_alias_or_handle{};
    bool complete_private_namespace{},independent_materialization_proved{},mutable_link_semantics_proved{};
};
inline Candidate candidate(ViewMode mode,const Report& topology,const HostFacts& h){
    if(!topology.valid()||!h.frozen_generation||!h.immutable_host_store||!h.portable_topology_proved)return Candidate::Unavailable;
    if(mode==ViewMode::TypedLogical)return Candidate::SharedVersionIndex;
    // Native planning may eventually require a recursive projection/walk.
    // No amount of other host facts substitutes for the bounded expansion.
    // Typed logical mode above retains the checked finite graph, not an
    // expanded native walk or actual permission to follow alias paths.
    if(!topology.expanded||!h.native_backend_admitted||!h.no_writable_alias_or_handle||!h.complete_private_namespace)return Candidate::Unavailable;
    if(mode==ViewMode::NativeReadOnlyLower)
        return h.readonly_projection_proved?Candidate::SharedReadOnlyProjection:Candidate::Unavailable;
    if(!h.independent_materialization_proved||
        ((topology.file_aliases||topology.directory_aliases)&&!h.mutable_link_semantics_proved))return Candidate::Unavailable;
    return Candidate::IndependentCopyOrClone;
}
}
