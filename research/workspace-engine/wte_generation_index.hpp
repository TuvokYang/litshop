#pragma once
// Derived WTE path-head index proof only. No second journal, storage API,
// file permissions, process launch, or path resolution. A physical adapter
// must feed the actual verified durable terminal records of the existing
// PREPARED/COMMITTED journal (including PreparedExisting and reversals).
#include <algorithm>
#include <cstdint>
#include <map>
#include <limits>
#include <memory>
#include <optional>
#include <set>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace wte::index {
using U64=std::uint64_t;
using Key=U64; // opaque already-normalized host path identity, not a raw path
using Version=std::optional<U64>;
struct Head {
    Version version; // empty is a known missing/tombstone, not an unknown name
    U64 revision{},stamp{}; // abstract exact native object proof token
    bool operator==(const Head&)const=default;
};
using Before=std::optional<Head>;
inline void need(bool value,const char* message){if(!value)throw std::runtime_error(message);}
struct Counters { U64 allocated{},live{},lookups{}; };
struct Node;
using Root=std::shared_ptr<const Node>;
struct Node {
    const Key key;
    const Head head;
    const Root left,right;
    const unsigned height;
    const std::shared_ptr<Counters> count;
    Node(Key k,Head h,Root l,Root r,std::shared_ptr<Counters> c):
        key(k),head(h),left(std::move(l)),right(std::move(r)),
        height(1+std::max(left?left->height:0u,right?right->height:0u)),count(std::move(c)){
        ++count->allocated;++count->live;
    }
    ~Node(){--count->live;}
};
inline unsigned height(const Root& root){return root?root->height:0;}
inline Root make(const std::shared_ptr<Counters>& stats,Key k,Head h,Root l={},Root r={}){
    return std::make_shared<const Node>(k,h,std::move(l),std::move(r),stats);
}
inline Root balanced(const std::shared_ptr<Counters>& stats,Key key,Head head,Root l,Root r){
    // Persistent AVL path-copy. Reuse untouched subtrees and allocate only
    // nodes on the changed path and bounded rotation participants.
    if(height(l)>height(r)+1){
        if(height(l->left)>=height(l->right))
            return make(stats,l->key,l->head,l->left,make(stats,key,head,l->right,r));
        auto pivot=l->right;
        return make(stats,pivot->key,pivot->head,
            make(stats,l->key,l->head,l->left,pivot->left),make(stats,key,head,pivot->right,r));
    }
    if(height(r)>height(l)+1){
        if(height(r->right)>=height(r->left))
            return make(stats,r->key,r->head,make(stats,key,head,l,r->left),r->right);
        auto pivot=r->left;
        return make(stats,pivot->key,pivot->head,
            make(stats,key,head,l,pivot->left),make(stats,r->key,r->head,pivot->right,r->right));
    }
    return make(stats,key,head,std::move(l),std::move(r));
}
inline Root put(const std::shared_ptr<Counters>& stats,const Root& root,Key key,Head head){
    if(!root)return make(stats,key,head);
    if(key==root->key){if(head==root->head)return root;return make(stats,key,head,root->left,root->right);}
    if(key<root->key){auto next=put(stats,root->left,key,head);if(next==root->left)return root;
        return balanced(stats,root->key,root->head,next,root->right);}
    auto next=put(stats,root->right,key,head);if(next==root->right)return root;
    return balanced(stats,root->key,root->head,root->left,next);
}
inline Before lookup(const Root& root,Key key,const std::shared_ptr<Counters>& stats){
    auto* n=root.get();
    while(n){++stats->lookups;if(key==n->key)return n->head;n=(key<n->key?n->left:n->right).get();}
    return {};
}
inline Root build(const std::shared_ptr<Counters>& stats,const std::vector<std::pair<Key,Head>>& initial,std::size_t first,std::size_t last){
    if(first==last)return {};
    auto mid=first+(last-first)/2;
    return make(stats,initial[mid].first,initial[mid].second,build(stats,initial,first,mid),build(stats,initial,mid+1,last));
}
inline void walk_nodes(const Root& root,std::set<const Node*>& seen,std::set<U64>& versions){
    if(!root||!seen.insert(root.get()).second)return;
    if(root->head.version)versions.insert(*root->head.version);
    walk_nodes(root->left,seen,versions);walk_nodes(root->right,seen,versions);
}

enum class ChangeKind { Tracked,ExplicitCreate,ReviewedExisting };
struct Delta {
    Key key;
    Before ledger_before; // current path head, including tombstone
    Version operation_before,operation_after; // exact existing journal refs
    ChangeKind kind;
    bool operator==(const Delta&)const=default;
};
inline bool valid_delta(const Delta& d){
    if(d.key==0||d.operation_before==d.operation_after||
        (d.operation_before&&*d.operation_before==0)||(d.operation_after&&*d.operation_after==0))return false;
    switch(d.kind){
        case ChangeKind::Tracked:return d.ledger_before&&d.ledger_before->version==d.operation_before;
        case ChangeKind::ExplicitCreate:return !d.ledger_before&&!d.operation_before&&d.operation_after;
        // For PreparedExisting the earlier *ordinary* creation never made a
        // ledger head. Before-image from the exact later review is retained
        // by this operation only. Host file proof is verified by the journal.
        case ChangeKind::ReviewedExisting:return !d.ledger_before&&d.operation_before.has_value();
    }
    return false;
}
struct CommitDelta { Delta delta;U64 actual_stamp{};bool operator==(const CommitDelta&)const=default; };
struct Terminal {
    U64 operation{},base{},generation{},original_base{};
    std::string actor;
    std::vector<CommitDelta> changes;
};
using Owner=std::shared_ptr<const int>;
struct Pin {
    Owner owner;
    U64 generation{};
    Root root;
    std::shared_ptr<Counters> stats;
    Before read(Key key)const{return lookup(root,key,stats);}
};
struct ActorDraft {
    Pin base;
    std::string actor;
    bool exact_points=true; // unknown exec/range membership requires exact global base
    std::map<Key,Before> observed;
    std::map<Key,Delta> changes;
    Before read(Key key){
        auto before=base.read(key);
        auto [it,inserted]=observed.emplace(key,before);
        need(inserted||it->second==before,"immutable actor read changed");return before;
    }
    void write(Key key,Version before,Version after,ChangeKind kind){
        auto expected=read(key);
        Delta d{key,expected,before,after,kind};
        need(valid_delta(d),"invalid explicit journal mutation");
        need(changes.emplace(key,std::move(d)).second,"fixture already has normalized delta for key");
    }
    // Ordinary generated output is not an index operation: no draft delta.
    void unknown_dependency(){exact_points=false;}
};
struct Preview {
    Owner owner;
    U64 operation{},base{},original_base{};
    std::string actor;
    std::vector<Delta> changes;
};
struct Collection {
    std::set<U64> additionally_reachable,collectable,held_unknown;
    std::size_t visited_nodes{};
};
class CheckpointCodec;
class GenerationIndex {
    friend class CheckpointCodec;
    Owner owner_=std::make_shared<const int>(0);
    std::shared_ptr<Counters> stats_=std::make_shared<Counters>();
    Root root_;
    U64 generation_{},last_operation_{};
    std::set<U64> journal_versions_; // permanent initial + durable before/after, independent of index nodes
public:
    explicit GenerationIndex(const std::vector<std::pair<Key,Head>>& initial){
        Key previous=0;
        for(const auto& [key,head]:initial){
            need(key>previous&&head.version&&*head.version>0&&head.revision==0&&head.stamp>0,"invalid initial head");
            previous=key;journal_versions_.insert(*head.version);
        }
        root_=build(stats_,initial,0,initial.size());
    }
    Pin pin()const{return {owner_,generation_,root_,stats_};} // O(1), no full map scan or copy
    ActorDraft begin(std::string actor)const{
        need(!actor.empty(),"missing actor");return {pin(),std::move(actor),true,{},{}};
    }
    Before read(Key key)const{return lookup(root_,key,stats_);}
    U64 generation()const{return generation_;}
    U64 allocated()const{return stats_->allocated;}
    U64 live()const{return stats_->live;}
    U64 lookups()const{return stats_->lookups;}
    unsigned root_height()const{return height(root_);}
    const std::set<U64>& retained_history()const{return journal_versions_;}

    /// Derived preview from exact observed head revisions only. Existing
    /// writer/owner approval and physical source checks remain separate.
    /// No tree allocation/publication until verified durable terminal.
    std::optional<Preview> prepare(const ActorDraft& draft,U64 operation)const{
        if(draft.base.owner!=owner_||operation<=last_operation_||draft.base.generation>generation_||draft.actor.empty()||
            (!draft.exact_points&&draft.base.generation!=generation_)||draft.changes.empty())return {};
        for(const auto& [key,expected]:draft.observed)
            if(draft.base.read(key)!=expected||read(key)!=expected)return {};
        Preview result{owner_,operation,generation_,draft.base.generation,draft.actor,{}};
        for(const auto& [key,d]:draft.changes){
            auto observed=draft.observed.find(key);
            if(key!=d.key||!valid_delta(d)||observed==draft.observed.end()||observed->second!=d.ledger_before||
                (d.kind==ChangeKind::ReviewedExisting&&draft.base.generation!=generation_))return {};
            result.changes.push_back(d);
        }
        return result;
    }

    /// Replay only after the existing journal authority has verified the
    /// frame, owner scope, immutable before/after bytes and terminal physical
    /// stamps. This projection does not authorize any mutation or write log.
    bool replay_terminal(const Terminal& frame){
        if(frame.operation<=last_operation_||frame.base!=generation_||generation_==std::numeric_limits<U64>::max()||frame.generation!=generation_+1||
            frame.original_base>frame.base||frame.actor.empty()||frame.changes.empty())return false;
        Key previous=0;
        for(const auto& c:frame.changes){
            const auto& d=c.delta;
            if(d.key<=previous||!valid_delta(d)||read(d.key)!=d.ledger_before||
                (d.kind==ChangeKind::ReviewedExisting&&frame.original_base!=frame.base)||
                (c.actual_stamp>0)!=d.operation_after.has_value())return false;
            previous=d.key;
        }
        Root next=root_;
        for(const auto& c:frame.changes)
            next=put(stats_,next,c.delta.key,{c.delta.operation_after,frame.generation,c.actual_stamp});
        for(const auto& c:frame.changes){
            if(c.delta.operation_before)journal_versions_.insert(*c.delta.operation_before);
            if(c.delta.operation_after)journal_versions_.insert(*c.delta.operation_after);
        }
        root_=std::move(next);generation_=frame.generation;last_operation_=frame.operation;return true;
    }
    bool publish_verified(Preview&& preview,const Terminal& terminal){
        auto owner=std::exchange(preview.owner,Owner{});
        if(owner!=owner_||terminal.operation!=preview.operation||terminal.base!=preview.base||
            terminal.original_base!=preview.original_base||terminal.actor!=preview.actor||
            terminal.changes.size()!=preview.changes.size())return false;
        for(std::size_t i=0;i<preview.changes.size();++i)if(terminal.changes[i].delta!=preview.changes[i])return false;
        return replay_terminal(terminal);
    }
    /// Explicit reachability inspection, not executed during Begin/put.
    /// Obsolete immutable INDEX nodes can be released; historic VERSION
    /// bytes cannot: initial/journal refs always pin them. Candidate names
    /// must already be known private draft version identities; unknown
    /// objects and ordinary live output never enter the reclaimable set.
    Collection inspect_gc(const std::vector<Pin>& active_roots,const std::set<U64>& prepared,
        const std::set<U64>& drafts,const std::set<U64>& known_private,std::set<U64> unknown_orphans={})const{
        Collection result;result.held_unknown=std::move(unknown_orphans);
        std::set<const Node*> visited;
        walk_nodes(root_,visited,result.additionally_reachable);
        for(const auto& pin:active_roots){need(pin.owner==owner_,"foreign active generation pin");
            walk_nodes(pin.root,visited,result.additionally_reachable);}
        result.visited_nodes=visited.size();
        result.additionally_reachable.insert(prepared.begin(),prepared.end());
        result.additionally_reachable.insert(drafts.begin(),drafts.end());
        for(auto id:known_private)
            if(!result.held_unknown.contains(id)&&!journal_versions_.contains(id)&&!result.additionally_reachable.contains(id))result.collectable.insert(id);
        return result;
    }
};
}
