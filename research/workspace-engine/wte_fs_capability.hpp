#pragma once
// Platform-neutral research contract, no OS headers, no path strings,
// commands, mounts, privileges, or implicit authorization.
#include <array>
#include <cstdint>
#include <optional>
#include <stdexcept>
#include <utility>

namespace wte::fs {
using U64=std::uint64_t;
enum class Host { Linux, Windows, Darwin };
enum class Volume { Other, NTFS, ReFS, APFS };
enum class Strategy { Disabled, Stream, LinuxFiclone, RefsExtents, DarwinCloneChild };
enum class CloneOutcome { Success, Unsupported, Failed, Conflict };
struct Identity {
    Host host;
    // FileIdInfo.FILE_ID_128 fits all 128 bits. Do not truncate ReFS IDs.
    std::array<U64,2> volume;
    std::array<U64,2> object;
    bool operator==(const Identity&) const=default;
    bool same_volume(const Identity& o) const { return host==o.host&&volume==o.volume; }
};
struct FileStamp {
    Identity id;
    U64 bytes{},mode_or_attributes{};
    std::array<std::int64_t,2> modified{},changed{};
    bool operator==(const FileStamp&) const=default;
};
struct Proof {
    FileStamp stamp;
    U64 links{};
    bool ordinary_local{},owner_verified{},metadata_supported{};
    bool operator==(const Proof&) const=default;
    bool safe() const {
        return links==1&&ordinary_local&&owner_verified&&metadata_supported;
    }
};
inline void check(bool ok,const char* what) { if(!ok) throw std::runtime_error(what); }
inline bool same_renamed_object(const FileStamp& before,const FileStamp& after) {
    // A rename can alter native change time; it cannot change exact identity,
    // length, ordinary attributes, or modification stamp. Callers must also
    // independently verify no-follow regular-file proof AND content.
    return before.id==after.id&&before.bytes==after.bytes
        &&before.mode_or_attributes==after.mode_or_attributes&&before.modified==after.modified;
}
inline void validate_fresh(const Proof& source,const Proof& target) {
    check(source.safe()&&target.safe()&&source.stamp.id.same_volume(target.stamp.id)
        &&source.stamp.id!=target.stamp.id&&target.stamp.bytes==0,
        "clone/copy requires trusted single-link ordinary source and fresh independent target");
}
// All facts are provided by a trusted host adapter's reviewed root/file
// probes. A platform/OS string is not a grant. Native candidate admission
// remains false until that adapter has passed its physical-host tests.
struct CapabilityFacts {
    Host host;
    Volume volume=Volume::Other;
    bool host_admitted=false, local_same_volume=false, checked_ordinary_metadata=false;
    bool block_refcounts=false, integrity_match=false, sparse_plain=false;
    bool clone_volume_flag=false, absent_leaf=false;
    U64 cluster_bytes{};
};
inline Strategy choose(const CapabilityFacts& f) {
    if(!f.host_admitted||!f.local_same_volume||!f.checked_ordinary_metadata) return Strategy::Disabled;
    if(f.host==Host::Linux) return Strategy::LinuxFiclone;
    if(f.host==Host::Windows) {
        if(!f.sparse_plain) return Strategy::Disabled; // unverified sparse/ADS features are not silently flattened
        // Deliberately narrow ReFS candidate; NTFS data-only stream is not
        // advertised as block clone. Sparse/ADS/ACL evidence is separate.
        if(f.volume==Volume::ReFS&&f.block_refcounts&&f.integrity_match&&f.sparse_plain
            &&(f.cluster_bytes==4096||f.cluster_bytes==65536)) return Strategy::RefsExtents;
        if(f.volume==Volume::NTFS||f.volume==Volume::ReFS) return Strategy::Stream;
    }
    if(f.host==Host::Darwin) {
        // fclonefileat creates an absent child. A preexisting target is a
        // conflict, never permission to overwrite it by a stream fallback.
        if(!f.absent_leaf) return Strategy::Disabled;
        if(f.volume==Volume::APFS&&f.clone_volume_flag) return Strategy::DarwinCloneChild;
        return Strategy::Stream;
    }
    return Strategy::Disabled;
}
// ReFS planner only; actual FSCTL is deliberately not compiled or enabled
// on this Linux test host. Aligned prefix is split into <4GiB ranges. The
// unaligned suffix must use exact positional streaming, not padded writes.
struct Extent { U64 offset{},length{}; };
class RefsRanges {
    U64 bytes_,cluster_,aligned_;
public:
    RefsRanges(U64 bytes,U64 cluster):bytes_(bytes),cluster_(cluster),aligned_(0) {
        check(cluster==4096||cluster==65536,"unknown ReFS cluster alignment");
        aligned_=bytes-(bytes%cluster);
    }
    U64 eof() const{return bytes_;}
    U64 aligned_bytes() const{return aligned_;}
    std::optional<Extent> next(U64 offset) const {
        check(offset<=aligned_&&offset%cluster_==0,"unaligned or out of range clone offset");
        if(offset==aligned_)return std::nullopt;
        constexpr U64 limit=(1ULL<<32)-1;
        U64 max=(limit/cluster_)*cluster_;
        U64 remaining=aligned_-offset;
        return Extent{offset,remaining<max?remaining:max};
    }
    Extent streamed_tail() const{return {aligned_,bytes_-aligned_};}
};
// A clone candidate may create the target itself (Darwin absent child) or
// take an exclusive-create handle (Linux/Windows); Unsupported is distinct
// from regular errors/conflict. Only a proven owned target may be reset.
template<class Handle> struct CloneAttempt {
    CloneOutcome outcome=CloneOutcome::Failed;
    std::optional<Handle> owned_target;
    std::optional<Identity> owned_identity;
};
struct CopyStats { U64 attempted{},reflinked{},fallback{},physical_bytes{},logical_bytes{}; };
// Backend interface, statically checked by instantiation:
// inspect(handle)->Proof; plan(target,proof)->Strategy;
// try_clone(src,target,proof,strategy)->CloneAttempt<Handle>;
// stream_target(target,attempt,proof)->fresh verified Handle;
// stream(src,dst,bytes)->exact transferred count; flush(dst);
// bound(target,dst)->bool; equal_bytes(src,dst)->bool.
// A successful clone with missing/unverified ownership proof is rejected.
// Staging path acquisition belongs to the backend, NEVER the caller/model.
template<class Backend>
typename Backend::Handle verified_copy(Backend& b,const typename Backend::Handle& source,
    const typename Backend::Target& target,bool force_stream,CopyStats& stats) {
    auto before=b.inspect(source);
    check(before.safe(),"unsafe source proof");
    auto strategy=b.plan(target,before);
    check(strategy!=Strategy::Disabled,"filesystem backend not admitted");
    CloneAttempt<typename Backend::Handle> attempt{CloneOutcome::Unsupported,std::nullopt,std::nullopt};
    if(!force_stream&&strategy!=Strategy::Stream) {
        ++stats.attempted;attempt=b.try_clone(source,target,before,strategy);
    }
    check(attempt.outcome==CloneOutcome::Success||attempt.outcome==CloneOutcome::Unsupported,
        "clone failed or target conflict; no silent stream fallback");
    bool cloned=attempt.outcome==CloneOutcome::Success;
    std::optional<Identity> owned=attempt.owned_identity;
    typename Backend::Handle dst=[&] {
        if(cloned) {
            check(attempt.owned_target.has_value()&&owned.has_value(),"clone missing owned target proof");
            return std::move(*attempt.owned_target);
        }
        auto fresh=b.stream_target(target,std::move(attempt),before);
        auto proof=b.inspect(fresh);
        validate_fresh(before,proof);
        check(b.bound(target,fresh),"stream target not bound");
        owned=proof.stamp.id;
        ++stats.fallback;
        auto count=b.stream(source,fresh,before.stamp.bytes);
        check(count==before.stamp.bytes,"stream returned incomplete bytes");
        stats.physical_bytes+=count;return fresh;
    }();
    b.flush(dst);
    auto after=b.inspect(dst);
    check(owned&&after.safe()&&after.stamp.id==*owned&&after.stamp.id.same_volume(before.stamp.id)
        &&after.stamp.id!=before.stamp.id&&after.stamp.bytes==before.stamp.bytes
        &&b.bound(target,dst)&&b.inspect(source)==before&&b.equal_bytes(source,dst)
        &&b.inspect(source)==before&&b.inspect(dst)==after&&b.bound(target,dst),
        "clone/copy receipt verification failed");
    if(cloned)++stats.reflinked;
    stats.logical_bytes+=before.stamp.bytes;
    return dst;
}
} // namespace wte::fs
