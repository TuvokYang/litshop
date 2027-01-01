#pragma once
// Optional derived checkpoint, NEVER a source of journal facts or permissions.
// Bound digest is supplied by the authoritative, independently verified journal
// host; a cache's own claimed checksum cannot authenticate its derived heads.
#include "wte_generation_index.hpp"
#include "wte_sha256.hpp"
#include <string_view>
namespace wte::index {
struct CheckpointWitness {
    // Opaque, already verified research/journal identity and exact prefix seal.
    // Sequence includes all frames, not only file mutations. Generation may
    // be the same at several distinct journal prefixes.
    std::string journal_id,prefix_seal,payload_sha256;
    U64 sequence{},generation{},last_operation{};
};
struct VerifiedPrefix {
    CheckpointWitness witness;
    // Derived by the authoritative reader, including historical before/after,
    // not obtained from the checkpoint. Needed even when cache accelerates the
    // path-head projection, and includes all protected initial versions.
    std::set<U64> retained_history;
};
struct DurableReachability {
    // Host independently verified writer lease, all durable histories,
    // pending frames, exact process leases & saved draft pins. Uncertain pins
    // (including ambiguous process death) block collection; do not guess TTL.
    bool complete=false;
    std::set<U64> process_versions,prepared_versions,draft_versions;
};
struct CacheWriter {
    std::string bytes;
    void u64(U64 n){for(unsigned i=0;i<8;++i)bytes.push_back(static_cast<char>((n>>(i*8))&255));}
    void text(std::string_view v){need(v.size()<=128,"checkpoint identifier bound");u64(v.size());bytes.append(v);}
};
class CacheReader {
    std::string_view bytes_;
    std::size_t at_{};
public:
    explicit CacheReader(std::string_view bytes):bytes_(bytes){}
    U64 u64(){need(bytes_.size()-at_>=8,"torn checkpoint integer");U64 n=0;for(unsigned i=0;i<8;++i)n|=U64(static_cast<unsigned char>(bytes_[at_++]))<<(i*8);return n;}
    std::string_view text(){const auto n=u64();need(n<=128&&bytes_.size()-at_>=n,"torn checkpoint text");auto v=bytes_.substr(at_,static_cast<std::size_t>(n));at_+=n;return v;}
    bool end()const{return at_==bytes_.size();}
};
inline bool digest_shape(std::string_view s){return s.size()==64&&std::all_of(s.begin(),s.end(),[](char c){return (c>='a'&&c<='f')||(c>='0'&&c<='9');});}
class CheckpointCodec {
    static constexpr U64 max_heads=500'000,max_bytes=21*1024*1024;
    static void write_heads(CacheWriter& w,const Root& root){
        if(!root)return;
        write_heads(w,root->left);w.u64(root->key);w.u64(root->head.version.value_or(0));w.u64(root->head.revision);w.u64(root->head.stamp);write_heads(w,root->right);
    }
public:
    // Must be made under the same verified journal-head/owner fence, after
    // successful terminal receipt. The caller attaches an independent witness
    // to that prefix only if the authoritative host can prove the binding.
    static std::string encode(const GenerationIndex& index,const CheckpointWitness& prefix){
        // v1 cache stores only legacy numeric head tokens. Do not silently
        // strip full proof metadata or reinterpret an authenticated AVL root.
        need(!index.require_commitments_,"legacy checkpoint cannot encode proof-enabled heads");
        need(!prefix.journal_id.empty()&&digest_shape(prefix.prefix_seal)&&prefix.generation==index.generation_&&
            prefix.last_operation==index.last_operation_&&prefix.sequence>0&&prefix.sequence>=prefix.generation,"invalid checkpoint prefix");
        CacheWriter body;write_heads(body,index.root_);const auto count=body.bytes.size()/32;
        need(count<=max_heads,"checkpoint head count bound");
        CacheWriter w;w.text("WTE-index-v1");w.text(prefix.journal_id);w.text(prefix.prefix_seal);w.u64(prefix.sequence);
        w.u64(prefix.generation);w.u64(prefix.last_operation);w.u64(count);w.bytes+=body.bytes;need(w.bytes.size()<=max_bytes,"checkpoint size bound");return w.bytes;
    }
    // Throws only inside optional cache decoder. Caller treats cache rejection
    // as a miss, not journal failure. Malformed *journal* must never be ignored.
    static std::optional<GenerationIndex> decode(std::string_view bytes,const VerifiedPrefix& expected){
        try{
            const auto& prefix=expected.witness;
            need(bytes.size()<=max_bytes&&digest_shape(prefix.payload_sha256)&&digest_shape(prefix.prefix_seal)&&
                proof::sha256_bytes(bytes)==prefix.payload_sha256,"checkpoint lacks independent digest binding");
            CacheReader r(bytes);need(r.text()=="WTE-index-v1"&&r.text()==prefix.journal_id&&r.text()==prefix.prefix_seal&&
                r.u64()==prefix.sequence&&r.u64()==prefix.generation&&r.u64()==prefix.last_operation,"wrong checkpoint prefix");
            need(!prefix.journal_id.empty()&&prefix.sequence>0&&prefix.sequence>=prefix.generation&&prefix.last_operation>=prefix.generation&&
                (prefix.generation>0)==(prefix.last_operation>0),"invalid verified generation");
            const auto count=r.u64();need(count<=max_heads&&count<=bytes.size()/32,"checkpoint row count bound");
            std::vector<std::pair<Key,Head>> heads;heads.reserve(static_cast<std::size_t>(count));Key previous=0;
            for(U64 i=0;i<count;++i){
                const auto key=r.u64(),version=r.u64(),revision=r.u64(),stamp=r.u64();
                need(key>previous&&revision<=prefix.generation&&((version>0)==(stamp>0))&&(version>0||revision>0)&&
                    (!version||expected.retained_history.contains(version)),"invalid checkpoint head");
                previous=key;
                // Legacy v1 contains only numeric head tokens. Construct the
                // value-initialized Head in its reserved vector slot; no
                // temporary move of the deliberately disengaged evidence.
                heads.emplace_back();
                auto& row=heads.back();row.first=key;
                auto& head=row.second;
                if(version)head.version.emplace(version);
                head.revision=revision;head.stamp=stamp;
            }
            need(r.end(),"extra checkpoint bytes");
            GenerationIndex restored({});restored.root_=build(restored.stats_,heads,0,heads.size());
            restored.generation_=prefix.generation;restored.last_operation_=prefix.last_operation;
            restored.journal_versions_=expected.retained_history;return restored;
        }catch(const std::runtime_error&){return {};}
    }
};
// Only consume the supplied verified committed snapshot plus suffix after the
// exact prefix. Callers must already verify the entire authoritative journal
// view (or a trusted journal reader continuation) and its current lease/head.
// If the suffix cannot project, retry from verified Init, never from another
// unverified cache. An authoritative replay failure stops recovery.
struct RebuiltIndex { GenerationIndex index;bool used_checkpoint=false; };
inline RebuiltIndex rebuild_verified(const std::vector<std::pair<Key,Head>>& initial,const std::vector<Terminal>& committed,
    std::string_view cache={},const VerifiedPrefix* prefix=nullptr){
    if(prefix&&prefix->witness.generation<=committed.size()){
        const auto offset=static_cast<std::size_t>(prefix->witness.generation);
        if((!offset&&prefix->witness.last_operation==0)||(offset&&committed[offset-1].generation==offset&&
            committed[offset-1].operation==prefix->witness.last_operation)){
            if(auto index=CheckpointCodec::decode(cache,*prefix)){
                bool ok=true;
                for(std::size_t i=offset;i<committed.size();++i)if(!index->replay_terminal(committed[i])){ok=false;break;}
                if(ok)return {std::move(*index),true};
            }
        }
    }
    GenerationIndex index(initial);
    for(const auto& frame:committed)need(index.replay_terminal(frame),"authoritative terminal replay failed");
    return {std::move(index),false};
}
inline Collection inspect_verified_gc(const GenerationIndex& index,const DurableReachability& durable,
    const std::vector<Pin>& in_process,const std::set<U64>& known_private,const std::set<U64>& unknown_orphans={}){
    auto prepared=durable.prepared_versions;prepared.insert(durable.process_versions.begin(),durable.process_versions.end());
    auto result=index.inspect_gc(in_process,prepared,durable.draft_versions,known_private,unknown_orphans);
    if(!durable.complete){result.held_unknown.insert(result.collectable.begin(),result.collectable.end());result.collectable.clear();}
    return result;
}
}
