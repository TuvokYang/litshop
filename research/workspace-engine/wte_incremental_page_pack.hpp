#pragma once
// Research-only derived immutable page pack. The trusted owner has already
// verified the original journal/terminal, both root commitments and scope.
// This module neither authenticates those facts nor authorizes any filesystem
// operation, physical absence, cache-only replay, version GC or a new log.
#include "wte_generation_index.hpp"

namespace wte::index {
constexpr std::size_t MAX_PACK_PAGES=8192,MAX_PACK_BYTES=8*1024*1024;
struct PackedPage {
    PointNode node;
    NodeCommitment commitment;
    std::string canonical_payload;
};
struct SharedPage {Key key{};NodeCommitment commitment;};
struct PackMetrics {
    U64 visited{},old_search_steps{},encoded_pages{},encoded_bytes{},shared_frontiers{};
};
struct IncrementalPagePack {
    PointAnchor before,after;
    // New reachable nodes in deterministic child-before-parent order.
    // Shared frontier nodes are canonical left-to-right and are not copied.
    std::vector<PackedPage> pages;
    std::vector<SharedPage> shared;
    PackMetrics metrics; // diagnostics, not authenticated authority
};
inline bool adjacent_prefix(const PointAnchor& before,const PointAnchor& after){
    const auto& a=before.prefix;const auto& b=after.prefix;
    if(!valid_anchor(before)||!valid_anchor(after)||a.scope!=b.scope||
        b.sequence<=a.sequence||a.prefix_digest==b.prefix_digest)return false;
    // Exact independently verified non-file event: same root, generation
    // and last file operation but a different journal prefix/sequence.
    if(b.generation==a.generation)return b.last_operation==a.last_operation&&before.root==after.root;
    return a.generation!=std::numeric_limits<U64>::max()&&b.generation==a.generation+1&&
        b.last_operation>a.last_operation&&before.root!=after.root;
}
inline const Node* locate_old(const Root& root,Key key,U64& steps){
    auto* node=root.get();
    for(U64 depth=0;node&&depth<MAX_POINT_PROOF_NODES;++depth){
        ++steps;if(node->key==key)return node;
        node=(key<node->key?node->left:node->right).get();
    }
    return nullptr;
}
inline const NodeCommitment* committed(const Root& r){
    return r?(r->commitment?&*r->commitment:nullptr):&empty_commitment();
}
inline bool ordered_key(Key key,std::optional<Key> low,std::optional<Key> high){
    return key&&(!low||key>*low)&&(!high||key<*high);
}
// Trusted prior AVL subtree already has its ordinary tree invariants. To
// graft a shared frontier in a new checked key interval, confirm its two
// extremal keys by bounded descents, rather than traversing all descendants.
inline bool old_subtree_in_range(const Node& n,std::optional<Key> low,std::optional<Key> high,U64& steps){
    auto* first=&n;auto* last=&n;
    for(U64 d=0;first->left;++d){if(d>=MAX_POINT_PROOF_NODES)return false;first=first->left.get();++steps;}
    for(U64 d=0;last->right;++d){if(d>=MAX_POINT_PROOF_NODES)return false;last=last->right.get();++steps;}
    return ordered_key(first->key,low,high)&&ordered_key(last->key,low,high);
}
inline std::optional<IncrementalPagePack> pack_incremental_pages(const Pin& before,const PointAnchor& expected_before,
    const Pin& after,const PointAnchor& expected_after){
    const auto old=bind_point_anchor(before,expected_before.prefix),next=bind_point_anchor(after,expected_after.prefix);
    if(!old||!next||*old!=expected_before||*next!=expected_after||!before.owner||before.owner!=after.owner||
        before.stats!=after.stats||!adjacent_prefix(expected_before,expected_after))return {};
    if(expected_before.prefix.generation==expected_after.prefix.generation&&before.root!=after.root)return {};
    IncrementalPagePack out{expected_before,expected_after,{},{},{}};
    std::set<std::string> seen;
    auto walk=[&](auto&& self,const Root& node,std::optional<Key> low,std::optional<Key> high,U64 depth)->bool{
        if(!node)return true;
        if(depth>MAX_POINT_PROOF_NODES||!node->commitment||!ordered_key(node->key,low,high)||
            node->head.revision>expected_after.prefix.generation||!seen.insert(node->commitment->digest).second)return false;
        ++out.metrics.visited;
        // Search by key in the old persistent AVL, then compare *exact
        // retained node identity*, not sibling position. Rotations can
        // move a whole shared subtree; its pointer remains unchanged.
        if(locate_old(before.root,node->key,out.metrics.old_search_steps)==node.get()){
            if(out.shared.size()>=MAX_PACK_PAGES+1)return false;
            out.shared.push_back({node->key,*node->commitment});
            ++out.metrics.shared_frontiers;return true;
        }
        const auto* l=committed(node->left);const auto* r=committed(node->right);
        if(!l||!r||!self(self,node->left,low,node->key,depth+1)||!self(self,node->right,node->key,high,depth+1))return false;
        if(out.pages.size()>=MAX_PACK_PAGES)return false;
        auto encoded=encode_committed_node(node->key,node->head,*l,*r);
        if(!encoded||encoded->commitment!=*node->commitment||
            encoded->payload.size()>MAX_PACK_BYTES-out.metrics.encoded_bytes)return false;
        out.metrics.encoded_bytes+=encoded->payload.size();++out.metrics.encoded_pages;
        out.pages.push_back({PointNode{node->key,node->head,*l,*r},std::move(encoded->commitment),std::move(encoded->payload)});
        return true;
    };
    if(!walk(walk,after.root,{},{},1))return {};
    return out;
}
struct PackVerification{bool valid=false;PackMetrics metrics;};
/// Independent bounded validation using an already-verified prior in-memory
/// Pin and independently verified after anchor. It cannot authenticate the
/// expected anchor from pack-owned bytes. Persistent/cross-process consumers
/// will need a trusted prior page receipt or equivalent Merkle proof, not a
/// raw pointer or a cache-owned list of old hashes.
inline PackVerification verify_incremental_pages(const Pin& before,const PointAnchor& expected_before,
    const PointAnchor& expected_after,const IncrementalPagePack& pack){
    const auto old=bind_point_anchor(before,expected_before.prefix);
    if(!old||*old!=expected_before||pack.before!=expected_before||pack.after!=expected_after||
        !adjacent_prefix(expected_before,expected_after)||pack.pages.size()>MAX_PACK_PAGES||pack.shared.size()>MAX_PACK_PAGES+1)return {};
    // Build only the bounded new page and reused frontier maps, never a
    // complete map of existing old heads or old immutable page payloads.
    std::map<std::string,std::size_t> pages,shared;
    U64 encoded_bytes=0;
    for(std::size_t i=0;i<pack.pages.size();++i){
        const auto& p=pack.pages[i];
        if(!commitment_shape(p.commitment)||!p.commitment.count||p.canonical_payload.empty()||
            p.canonical_payload.size()>MAX_PACK_BYTES-encoded_bytes||!pages.emplace(p.commitment.digest,i).second)return {};
        encoded_bytes+=p.canonical_payload.size();
    }
    for(std::size_t i=0;i<pack.shared.size();++i){
        const auto& f=pack.shared[i];
        if(!f.key||!commitment_shape(f.commitment)||!f.commitment.count||pages.contains(f.commitment.digest)||
            !shared.emplace(f.commitment.digest,i).second)return {};
    }
    PackMetrics metrics;std::set<std::string> visited;std::size_t page_order=0,frontier_order=0;
    auto walk=[&](auto&& self,const NodeCommitment& expected,std::optional<Key> low,std::optional<Key> high,U64 depth)->bool{
        if(!commitment_shape(expected))return false;
        if(!expected.count)return true;
        if(depth>MAX_POINT_PROOF_NODES||!visited.insert(expected.digest).second)return false;
        ++metrics.visited;
        if(auto it=shared.find(expected.digest);it!=shared.end()){
            const auto& f=pack.shared[it->second];
            // Confirm the exact prior subtree commitment and its placement
            // under the new key interval without visiting its entire closure.
            const auto* n=locate_old(before.root,f.key,metrics.old_search_steps);
            if(it->second!=frontier_order++||f.commitment!=expected||!n||!n->commitment||
                *n->commitment!=expected||!old_subtree_in_range(*n,low,high,metrics.old_search_steps))return false;
            ++metrics.shared_frontiers;return true;
        }
        const auto it=pages.find(expected.digest);if(it==pages.end())return false;
        const auto& p=pack.pages[it->second];const auto& n=p.node;
        if(!ordered_key(n.key,low,high)||n.head.revision>expected_after.prefix.generation||p.commitment!=expected)return false;
        auto encoded=encode_committed_node(n.key,n.head,n.left,n.right);
        if(!encoded||encoded->commitment!=expected||encoded->payload!=p.canonical_payload)return false;
        if(!self(self,n.left,low,n.key,depth+1)||!self(self,n.right,n.key,high,depth+1)||it->second!=page_order++)return false;
        ++metrics.encoded_pages;metrics.encoded_bytes+=encoded->payload.size();
        return true;
    };
    if(!walk(walk,expected_after.root,{},{},1)||page_order!=pack.pages.size()||
        frontier_order!=pack.shared.size()||metrics.encoded_bytes!=encoded_bytes)return {};
    // A no-file-effect checkpoint cannot smuggle a new page or unrelated
    // old subtree. An equal root uses the one exact prior root witness.
    if(expected_before.prefix.generation==expected_after.prefix.generation&&!pack.pages.empty())return {};
    return {true,metrics};
}
}
