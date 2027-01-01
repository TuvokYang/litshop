#pragma once
// Derived WTE path-head index proof only. No second journal, storage API,
// file permissions, process launch, or path resolution. A physical adapter
// must feed the actual verified durable terminal records of the existing
// PREPARED/COMMITTED journal (including PreparedExisting and reversals).
#include "wte_fs_capability.hpp"
#include "wte_sha256.hpp"
#include <algorithm>
#include <bit>
#include <string_view>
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
// Optional full synthetic witness for the proof-enabled derived index.
// Old fixtures use only opaque tokens; they cannot produce a proof-enabled
// root. This does not itself prove any physical object or authorize reads.
struct HeadEvidence {
    fs::FileStamp physical;
    std::string content_sha256,metadata_sha256;
    bool operator==(const HeadEvidence&)const=default;
};
struct Head {
    Version version; // empty is a known missing/tombstone, not an unknown name
    U64 revision{},stamp{}; // abstract exact native object proof token
    std::optional<HeadEvidence> evidence{};
    bool operator==(const Head&)const=default;
};
using Before=std::optional<Head>;
inline void need(bool value,const char* message){if(!value)throw std::runtime_error(message);}
// Domain-separated canonical little-endian encoding. Numeric key and
// version IDs are the existing opaque index IDs, not raw filesystem paths.
struct CommitmentWriter {
    std::string bytes;
    void word(U64 n){for(unsigned i=0;i<8;++i)bytes.push_back(static_cast<char>((n>>(i*8))&255));}
    void text(std::string_view s){word(s.size());bytes.append(s);}
    template<std::size_t N>void id(const std::array<std::uint8_t,N>& v){for(auto b:v)bytes.push_back(static_cast<char>(b));}
};
inline bool commitment_digest(std::string_view s){
    return s.size()==64&&s.find_first_not_of("abcdef0123456789")==s.npos&&s.find_first_not_of('0')!=s.npos;
}
inline bool committed_head(const Head& h){
    if(!h.version)return h.revision>0&&h.stamp==0&&!h.evidence;
    if(!*h.version||!h.stamp||!h.evidence)return false;
    const auto& e=*h.evidence;const auto& id=e.physical.id;
    return (id.host==fs::Host::Linux||id.host==fs::Host::Windows||id.host==fs::Host::Darwin)&&
        id.volume!=std::array<U64,2>{}&&id.object!=std::array<U64,2>{}&&
        commitment_digest(e.content_sha256)&&commitment_digest(e.metadata_sha256);
}
inline void put_committed_head(CommitmentWriter& w,const Head& h){
    w.word(h.version.value_or(0));w.word(h.revision);w.word(h.stamp);w.word(h.evidence.has_value()?1:0);
    if(h.evidence){
        const auto& e=*h.evidence;const auto& x=e.physical;
        w.word(static_cast<U64>(x.id.host));for(auto v:x.id.volume)w.word(v);for(auto v:x.id.object)w.word(v);
        w.word(x.bytes);w.word(x.mode_or_attributes);
        for(auto v:x.modified)w.word(std::bit_cast<U64>(v));
        for(auto v:x.changed)w.word(std::bit_cast<U64>(v));
        w.text(e.content_sha256);w.text(e.metadata_sha256);
    }
}
constexpr U64 MAX_COMMITTED_NODES=1'000'000,MAX_POINT_PROOF_NODES=64;
struct NodeCommitment {
    std::string digest;U64 count{},height{};
    bool operator==(const NodeCommitment&)const=default;
};
inline const NodeCommitment& empty_commitment(){
    static const NodeCommitment empty{proof::sha256_bytes("wte:index:point:empty:v1"),0,0};
    return empty;
}
inline bool commitment_shape(const NodeCommitment& n){
    if(!n.count)return n==empty_commitment();
    return n.count<=MAX_COMMITTED_NODES&&n.height>0&&n.height<=MAX_POINT_PROOF_NODES&&n.height<=n.count&&commitment_digest(n.digest);
}
inline void put_commitment(CommitmentWriter& w,const NodeCommitment& n){w.text(n.digest);w.word(n.count);w.word(n.height);}
struct EncodedNode {NodeCommitment commitment;std::string payload;};
/// Single canonical encoding for path-copy commitments and the derived
/// incremental page packet. The original digest domain and bytes remain
/// exactly the same; no cache record becomes terminal authority.
inline std::optional<EncodedNode> encode_committed_node(Key key,const Head& head,const NodeCommitment& l,const NodeCommitment& r){
    if(!key||!committed_head(head)||!commitment_shape(l)||!commitment_shape(r)||
        l.count+r.count>=MAX_COMMITTED_NODES||l.height>r.height+1||r.height>l.height+1)return {};
    auto count=l.count+r.count+1,height=1+std::max(l.height,r.height);
    if(height>MAX_POINT_PROOF_NODES)return {};
    CommitmentWriter w;w.text("wte:index:point:node:v1");w.word(key);put_committed_head(w,head);
    put_commitment(w,l);put_commitment(w,r);w.word(count);w.word(height);
    auto digest=proof::sha256_bytes(w.bytes);
    return EncodedNode{NodeCommitment{std::move(digest),count,height},std::move(w.bytes)};
}
inline std::optional<NodeCommitment> commit_node(Key key,const Head& head,const NodeCommitment& l,const NodeCommitment& r){
    auto encoded=encode_committed_node(key,head,l,r);
    if(!encoded)return {};
    return std::move(encoded->commitment);
}
struct Counters { U64 allocated{},live{},lookups{},commitment_hashes{}; };
struct Node;
using Root=std::shared_ptr<const Node>;
struct Node {
    const Key key;
    const Head head;
    const Root left,right;
    const unsigned height;
    const std::shared_ptr<Counters> count;
    const std::optional<NodeCommitment> commitment;
    static std::optional<NodeCommitment> compute(Key k,const Head& h,const Root& l,const Root& r){
        if((l&&!l->commitment)||(r&&!r->commitment))return {};
        return commit_node(k,h,l?*l->commitment:empty_commitment(),r?*r->commitment:empty_commitment());
    }
    Node(Key k,Head h,Root l,Root r,std::shared_ptr<Counters> c):
        key(k),head(h),left(std::move(l)),right(std::move(r)),
        height(1+std::max(left?left->height:0u,right?right->height:0u)),count(std::move(c)),
        commitment(compute(k,head,left,right)){
        ++count->allocated;++count->live;if(commitment)++count->commitment_hashes;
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
struct CommitDelta { Delta delta;U64 actual_stamp{};std::optional<HeadEvidence> evidence{};bool operator==(const CommitDelta&)const=default; };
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
    U64 last_operation{};bool commitments_enabled{};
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
    bool require_commitments_{};
    std::set<U64> journal_versions_; // permanent initial + durable before/after, independent of index nodes
public:
    explicit GenerationIndex(const std::vector<std::pair<Key,Head>>& initial,bool commitments=false):require_commitments_(commitments){
        need(!commitments||initial.size()<=MAX_COMMITTED_NODES,"proof-enabled index size bound");
        Key previous=0;
        for(const auto& [key,head]:initial){
            need(key>previous&&head.version&&*head.version>0&&head.revision==0&&head.stamp>0,"invalid initial head");
            need(commitments?committed_head(head):!head.evidence,"initial full head proof unavailable or legacy mixed");
            previous=key;journal_versions_.insert(*head.version);
        }
        root_=build(stats_,initial,0,initial.size());
        need(!require_commitments_||!root_||root_->commitment.has_value(),"initial commitment unavailable");
    }
    Pin pin()const{return {owner_,generation_,root_,stats_,last_operation_,require_commitments_};} // O(1), no full map scan or copy
    ActorDraft begin(std::string actor)const{
        need(!actor.empty(),"missing actor");return {pin(),std::move(actor),true,{},{}};
    }
    Before read(Key key)const{return lookup(root_,key,stats_);}
    U64 generation()const{return generation_;}
    U64 allocated()const{return stats_->allocated;}
    U64 live()const{return stats_->live;}
    U64 lookups()const{return stats_->lookups;}
    U64 commitment_hashes()const{return stats_->commitment_hashes;}
    unsigned root_height()const{return height(root_);}
    const std::set<U64>& retained_history()const{return journal_versions_;}

    /// Derived preview from exact observed head revisions only. Existing
    /// writer/owner approval and physical source checks remain separate.
    /// No tree allocation/publication until verified durable terminal.
    std::optional<Preview> prepare(const ActorDraft& draft,U64 operation)const{
        if(draft.base.owner!=owner_||draft.base.commitments_enabled!=require_commitments_||operation<=last_operation_||draft.base.generation>generation_||draft.actor.empty()||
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
                (c.actual_stamp>0)!=d.operation_after.has_value()||
                (require_commitments_?!committed_head(Head{d.operation_after,frame.generation,c.actual_stamp,c.evidence}):c.evidence.has_value()))return false;
            previous=d.key;
        }
        Root next=root_;
        for(const auto& c:frame.changes)
            next=put(stats_,next,c.delta.key,{c.delta.operation_after,frame.generation,c.actual_stamp,c.evidence});
        if(require_commitments_&&next&&!next->commitment)return false;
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

// This is a logical point proof against an INDEPENDENT expected anchor.
// The anchor's scope/prefix come from a host-verified journal, not from a
// cache-owned hash or agent text. No proof is physical absence, authority,
// glob membership, permissions, or durable replay by itself.
using ScopeId=std::array<std::uint8_t,16>;
enum class ProofSubject:U64 {Study=1,IndependentChat=2};
struct ProofScope {
    ProofSubject kind{};
    ScopeId workspace,journal,subject;
    U64 project_revision{},policy_revision{},writer_epoch{};
    bool operator==(const ProofScope&)const=default;
};
struct PrefixBinding {
    ProofScope scope;U64 sequence{},generation{},last_operation{};
    std::string prefix_digest;
    bool operator==(const PrefixBinding&)const=default;
};
inline bool valid_prefix(const PrefixBinding& p){
    const ScopeId zero{};
    return (p.scope.kind==ProofSubject::Study||p.scope.kind==ProofSubject::IndependentChat)&&
        p.scope.workspace!=zero&&p.scope.journal!=zero&&p.scope.subject!=zero&&p.scope.writer_epoch>0&&
        p.sequence>0&&p.sequence>=p.generation&&p.last_operation>=p.generation&&
        (p.generation==0||p.last_operation>0)&&commitment_digest(p.prefix_digest);
}
struct PointAnchor {
    PrefixBinding prefix;NodeCommitment root;std::string binding_digest;
    bool operator==(const PointAnchor&)const=default;
};
inline std::string anchor_digest(const PrefixBinding& p,const NodeCommitment& root){
    CommitmentWriter w;w.text("wte:index:point:anchor:v1");w.word(static_cast<U64>(p.scope.kind));w.id(p.scope.workspace);w.id(p.scope.journal);w.id(p.scope.subject);
    w.word(p.scope.project_revision);w.word(p.scope.policy_revision);w.word(p.scope.writer_epoch);
    w.word(p.sequence);w.word(p.generation);w.word(p.last_operation);w.text(p.prefix_digest);put_commitment(w,root);
    return proof::sha256_bytes(w.bytes);
}
inline bool valid_anchor(const PointAnchor& a){
    return valid_prefix(a.prefix)&&commitment_shape(a.root)&&
        a.binding_digest==anchor_digest(a.prefix,a.root);
}
// Pin root must already be independently matched to the supplied prefix by
// the journal owner; this helper cannot discover or authenticate that fact.
inline std::optional<PointAnchor> bind_point_anchor(const Pin& pin,const PrefixBinding& p){
    if(!pin.owner||!pin.commitments_enabled||!valid_prefix(p)||pin.generation!=p.generation||
        pin.last_operation!=p.last_operation||(pin.root&&!pin.root->commitment))return {};
    auto root=pin.root?*pin.root->commitment:empty_commitment();
    return PointAnchor{p,root,anchor_digest(p,root)};
}
struct PointNode {Key key;Head head;NodeCommitment left,right;};
struct PointProof {PointAnchor anchor;Key key{};std::vector<PointNode> nodes;};
inline std::optional<PointProof> prove_point(const Pin& pin,const PointAnchor& expected,Key key){
    const auto anchor=bind_point_anchor(pin,expected.prefix);
    if(!key||!anchor||*anchor!=expected)return {};
    PointProof result{expected,key,{}};auto cursor=pin.root;
    while(cursor){
        if(result.nodes.size()>=MAX_POINT_PROOF_NODES)return {};
        result.nodes.push_back({cursor->key,cursor->head,cursor->left?*cursor->left->commitment:empty_commitment(),
            cursor->right?*cursor->right->commitment:empty_commitment()});
        if(cursor->key==key)break;
        cursor=key<cursor->key?cursor->left:cursor->right;
    }
    return result;
}
struct PointVerification {bool valid=false;Before head;};
inline PointVerification verify_point(const PointAnchor& expected,Key key,const PointProof& proof){
    if(!key||proof.key!=key||proof.anchor!=expected||!valid_anchor(expected)||proof.nodes.size()>MAX_POINT_PROOF_NODES)return {};
    auto cursor=expected.root;std::optional<Key> low,high;
    for(std::size_t i=0;i<proof.nodes.size();++i){
        const auto& n=proof.nodes[i];
        if(!cursor.count||(low&&n.key<=*low)||(high&&n.key>=*high)||n.head.revision>expected.prefix.generation)return {};
        const auto digest=commit_node(n.key,n.head,n.left,n.right);
        if(!digest||*digest!=cursor)return {};
        if(n.key==key)return i+1==proof.nodes.size()?PointVerification{true,n.head}:PointVerification{};
        if(key<n.key){high=n.key;cursor=n.left;}else{low=n.key;cursor=n.right;}
    }
    // Distinguish untracked key (valid proof of no ledger entry) from a
    // protected tombstone (present Head with absent version/revision).
    return cursor==empty_commitment()?PointVerification{true,{}}:PointVerification{};
}
}
