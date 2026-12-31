// Included inside namespace wte, after the shared Delta/Operation/Event
// definitions. Research-only binary append log; not the SQLite product store.
// Explicit little-endian integers and bounded strings; CRC detects damage,
// not a malicious same-owner rewrite. One private journal writer via flock.
constexpr U64 JOURNAL_FRAME_LIMIT = 1024 * 1024;
struct Wire {
    std::string bytes;
    std::size_t cursor{};
    void put(U64 x) { for (unsigned i=0; i<8; ++i) bytes.push_back(static_cast<char>((x >> (8*i)) & 0xff)); }
    U64 get() {
        require(cursor <= bytes.size() && bytes.size()-cursor >= 8, "short journal integer");
        U64 x=0;
        for (unsigned i=0; i<8; ++i) x |= static_cast<U64>(static_cast<unsigned char>(bytes[cursor++])) << (8*i);
        return x;
    }
    void str(std::string_view x) { require(x.size() <= 4096, "journal string bound"); put(x.size()); bytes.append(x); }
    std::string str() {
        U64 n=get();
        require(n <= 4096 && n <= bytes.size()-cursor, "short journal string");
        auto x=bytes.substr(cursor, static_cast<std::size_t>(n)); cursor += static_cast<std::size_t>(n); return x;
    }
    Path path() { auto p=str(); static_cast<void>(components(p)); return p; }
    void end() const { require(cursor==bytes.size(), "trailing journal data"); }
};
U64 crc32(std::string_view bytes) {
    std::uint32_t crc=0xffffffffU;
    for (unsigned char b:bytes) {
        crc ^= b;
        for (int i=0;i<8;++i) crc=(crc>>1) ^ ((crc&1U) ? 0xedb88320U : 0U);
    }
    return crc ^ 0xffffffffU;
}
void put_time(Wire& w, timespec t) { w.put(static_cast<U64>(t.tv_sec)); w.put(static_cast<U64>(t.tv_nsec)); }
timespec get_time(Wire& w) {
    auto seconds=w.get(), nanos=w.get();
    require(seconds <= static_cast<U64>(std::numeric_limits<time_t>::max()) && nanos < 1000000000, "invalid fixture time");
    return {static_cast<time_t>(seconds),static_cast<long>(nanos)};
}
void put_stamp(Wire& w, const Stamp& s) {
    w.put(static_cast<U64>(s.dev)); w.put(static_cast<U64>(s.ino)); w.put(s.mode);
    w.put(static_cast<U64>(s.size)); put_time(w,s.modified); put_time(w,s.changed);
}
Stamp get_stamp(Wire& w) {
    auto dev=w.get(), ino=w.get(), mode=w.get(), size=w.get();
    require(dev <= std::numeric_limits<dev_t>::max() && ino > 0 && ino <= std::numeric_limits<ino_t>::max()
            && mode <= 0777 && size <= FILE_LIMIT, "invalid persisted stamp");
    auto modified=get_time(w), changed=get_time(w);
    return {static_cast<dev_t>(dev),static_cast<ino_t>(ino),static_cast<mode_t>(mode),
            static_cast<off_t>(size),modified,changed};
}
void put_optional_stamp(Wire& w, const std::optional<Stamp>& s) {
    w.put(s ? 1 : 0); if(s) put_stamp(w,*s);
}
std::optional<Stamp> get_optional_stamp(Wire& w) {
    auto exists=w.get(); require(exists <= 1,"invalid stamp flag");
    if(exists) return get_stamp(w);
    return std::nullopt;
}
void put_ref(Wire& w, VersionRef id, const Versions& versions) {
    w.put(id.value_or(0));
    if (!id) return;
    auto v=versions.record(*id);
    w.put(v.metadata.mode); put_time(w,v.metadata.modified); w.put(v.metadata.size); put_stamp(w,v.sealed);
}
VersionRef get_ref(Wire& w, Versions& versions) {
    auto id=w.get(); if(!id) return std::nullopt;
    auto mode=w.get(); auto modified=get_time(w); auto size=w.get(); auto sealed=get_stamp(w);
    require(mode <= 0777 && size <= FILE_LIMIT && size==static_cast<U64>(sealed.size),
            "invalid persisted version metadata");
    versions.register_known(id,{{static_cast<mode_t>(mode),modified,size},sealed});
    return id;
}
void verify_native_evidence(const NativeEvidence& evidence,const std::vector<Delta>& changes) {
    require(evidence.advisory_events<=1024&&evidence.effects.size()<=512
        &&(evidence.hint_available||(evidence.hint_incomplete&&!evidence.advisory_events)),"invalid native evidence bounds");
    std::set<Path> selected;
    for(const auto& path:evidence.selected_inputs){
        static_cast<void>(components(path));require(selected.insert(path).second,"duplicate selected native input");
    }
    require(selected.size()<=256,"native input manifest bound");
    std::map<Path,Delta> written;
    for(const auto& d:changes)require(written.emplace(d.path,d).second
        &&(!d.before||selected.empty()||selected.contains(d.path)),"duplicate or out-of-scope native delta");
    std::set<Path> seen;
    for(const auto& f:evidence.effects) {
        static_cast<void>(components(f.path));
        require(seen.insert(f.path).second,"duplicate native effect");
        auto d=written.find(f.path);
        bool moved=f.kind==EffectKind::ProvenMoveToProtected||f.kind==EffectKind::ProvenMoveToNew;
        require(moved==f.origin.has_value()&&moved==f.staged_move_id.has_value()
            &&(!f.origin||*f.origin!=f.path)&&(!f.staged_move_id||f.staged_move_id->second!=0),"invalid native move evidence");
        if(f.origin){static_cast<void>(components(*f.origin));require(selected.empty()||selected.contains(*f.origin),"move origin outside selected native inputs");}
        if(f.kind==EffectKind::OrdinaryOutput){require(d==written.end(),"ordinary output entered reversible delta");continue;}
        // A verified move into a protected target can have byte/metadata
        // identical content; record the lineage without forcing a version.
        if(f.kind==EffectKind::ProvenMoveToProtected&&d==written.end())continue;
        require(d!=written.end(),"effect not in native delta");
        if(f.kind==EffectKind::ProtectedDelete)require(d->second.before&&!d->second.after,"delete delta mismatch");
        else if(f.kind==EffectKind::ProvenMoveToNew)require(!d->second.before&&d->second.after,"new move delta mismatch");
        else require(d->second.before&&d->second.after,"protected edit delta mismatch");
        written.erase(d);
    }
    require(written.empty(),"native delta omitted effect");
}
void put_native(Wire& w,const NativeEvidence& n) {
    require(!n.selected_inputs.empty(),"native new record lacks explicit input scope");
    w.put(2); // fixture-only evidence with explicit selected input set, NOT MXC receipt
    w.put(n.hint_available?1:0);w.put(n.hint_incomplete?1:0);w.put(n.advisory_events);w.put(n.effects.size());
    for(const auto& f:n.effects){w.str(f.path);w.put(static_cast<U64>(f.kind));w.put(f.origin?1:0);
        if(f.origin){w.str(*f.origin);w.put(f.staged_move_id->first);w.put(f.staged_move_id->second);}}
    w.put(n.complete_known_base?1:0);w.put(n.selected_inputs.size());for(const auto& path:n.selected_inputs)w.str(path);
}
NativeEvidence get_native(Wire& w) {
    auto tag=w.get();require(tag==1||tag==2,"unknown native evidence contract");
    auto available=w.get(),incomplete=w.get(),count=w.get(),effects=w.get();
    require(available<=1&&incomplete<=1&&count<=1024&&effects<=512,"invalid native trace record");
    NativeEvidence result{available!=0,incomplete!=0,count,{},true,{}};
    for(U64 i=0;i<effects;++i) {
        auto path=w.path();auto kind=w.get(),origin=w.get();
        require(kind<=static_cast<U64>(EffectKind::OrdinaryOutput)&&origin<=1,"invalid native effect kind");
        std::optional<Path> from;std::optional<std::pair<U64,U64>> move;
        if(origin){from=w.path();auto dev=w.get(),ino=w.get();move=std::pair<U64,U64>{dev,ino};}
        result.effects.push_back({path,static_cast<EffectKind>(kind),from,move});
    }
    if(tag==2){
        auto complete=w.get(),selected=w.get();
        require(complete<=1&&selected>0&&selected<=256,"invalid native selected scope");
        result.complete_known_base=complete!=0;
        for(U64 i=0;i<selected;++i)result.selected_inputs.push_back(w.path());
    }
    return result;
}
bool same_renamed_inode(const Stamp& original,const Stamp& now) {
    // A same-volume rename may alter ctime. It must preserve original
    // device/inode, mode, size, mtime and verified content.
    return fs::same_renamed_object(portable_stamp(original),portable_stamp(now));
}
struct PathReceipt {
    Delta delta;
    std::optional<Stamp> before_stamp;
    Path staging;
    Stamp move_stamp;
};
struct TerminalStageReceipt { PathReceipt original; Stamp terminal_stamp; };
#include "wte_host_journal.inc"
// Owner-authorized resumption is a separate admission event in the same
// pending operation, NOT a new file operation or standing permission.
struct RecoveryOwner {
    std::string workspace,subject_kind,subject,actor,task,session,lease;
    U64 project_revision{},policy_revision{},writer_epoch{};
    bool operator==(const RecoveryOwner&)const=default;
};
struct RecoveryPathObservation {
    Path path;bool applied{};
    std::optional<Stamp> live,stage;
    std::string live_sha,stage_sha;
    bool operator==(const RecoveryPathObservation&)const=default;
};
struct RecoveryAdmission {
    U64 operation{},base{},prefix_bytes{};
    std::string request_id,prepared_digest,head_digest,review_id,review_digest;
    RecoveryOwner owner;
    std::vector<RecoveryPathObservation> observations;
    bool operator==(const RecoveryAdmission&)const=default;
};
void put_recovery(Wire& w,const RecoveryAdmission& a){
    w.put(a.operation);w.put(a.base);w.put(a.prefix_bytes);w.str(a.request_id);w.str(a.prepared_digest);w.str(a.head_digest);w.str(a.review_id);w.str(a.review_digest);
    const auto& o=a.owner;w.str(o.workspace);w.str(o.subject_kind);w.str(o.subject);w.str(o.actor);w.str(o.task);w.str(o.session);w.str(o.lease);
    w.put(o.project_revision);w.put(o.policy_revision);w.put(o.writer_epoch);w.put(a.observations.size());
    for(const auto& p:a.observations){w.str(p.path);w.put(p.applied?1:0);put_optional_stamp(w,p.live);put_optional_stamp(w,p.stage);w.str(p.live_sha);w.str(p.stage_sha);}
}
std::string recovery_review_digest(RecoveryAdmission a){a.review_digest.clear();Wire w;w.str("wte:owner-recovery-review:v1");put_recovery(w,a);require(w.bytes.size()<=JOURNAL_FRAME_LIMIT,"recovery review bound");return sha256_bytes(w.bytes);}
RecoveryAdmission get_recovery(Wire& w){
    RecoveryAdmission a;a.operation=w.get();a.base=w.get();a.prefix_bytes=w.get();a.request_id=w.str();a.prepared_digest=w.str();a.head_digest=w.str();a.review_id=w.str();a.review_digest=w.str();
    auto& o=a.owner;o.workspace=w.str();o.subject_kind=w.str();o.subject=w.str();o.actor=w.str();o.task=w.str();o.session=w.str();o.lease=w.str();o.project_revision=w.get();o.policy_revision=w.get();o.writer_epoch=w.get();
    require(a.operation>0&&a.prefix_bytes>0&&host_id(a.request_id)&&hash_shape(a.prepared_digest)&&hash_shape(a.head_digest)&&host_id(a.review_id)&&hash_shape(a.review_digest)&&
        host_id(o.workspace)&&host_id(o.subject)&&host_id(o.actor)&&host_id(o.session)&&host_id(o.lease)&&(o.task.empty()||host_id(o.task))&&(o.subject_kind=="study"||o.subject_kind=="chat")&&o.writer_epoch>0,"invalid recovery binding");
    auto count=w.get();require(count>0&&count<=4096,"recovery observation count");std::set<Path> paths;
    for(U64 i=0;i<count;++i){RecoveryPathObservation p;p.path=w.path();auto applied=w.get();require(applied<=1&&paths.insert(p.path).second,"invalid recovery position");p.applied=applied!=0;
        p.live=get_optional_stamp(w);p.stage=get_optional_stamp(w);p.live_sha=w.str();p.stage_sha=w.str();
        require((p.live?hash_shape(p.live_sha):p.live_sha.empty())&&(p.stage?hash_shape(p.stage_sha):p.stage_sha.empty()),"invalid recovery observed bytes");a.observations.push_back(std::move(p));}
    require(a.review_digest==recovery_review_digest(a),"recovery review digest mismatch");return a;
}
struct Publication {
    U64 operation, base;
    Intent intent;
    std::string actor, action;
    std::optional<U64> reversal_of;
    std::vector<PathReceipt> receipts;
    std::optional<RebaseWitness> rebase;
    std::optional<NativeEvidence> native;
    std::map<Path,AdoptedBefore> adopted={}; // same transaction; never a separate creation/baseline event
    std::optional<HostRequest> host=std::nullopt;
    std::string prepared_digest={}; // exact durable wrapped PREPARED frame
};
enum class Record : U64 { Init=1, Prepared=2, Committed=3, SimpleEvent=5, PreparedRebase=6, PreparedNative=7, NativeCheckpoint=8, CommittedWithStaging=9, PreparedExisting=10, RecoveryAdmission=12 };
enum class Fault { None, AfterPrepare, AfterFirstPublish, AfterSecondPublish, AfterAllPublish, AfterCommit, BeforeSqliteCommit };
enum class JournalKind { Binary, Sqlite };
class JournalPort {
public:
    virtual ~JournalPort()=default;
    virtual const Root& storage() const=0;
    virtual std::vector<Wire> load()=0;
    virtual void append(Wire&&)=0;
    virtual U64 size() const=0; // logical frame bytes, same metric for both stores
    virtual U64 file_bytes() const=0; // apparent file data bytes, not disk allocation
    virtual bool unchanged()=0; // conservative GC fence, under existing owner writer lease
    virtual void fixture_abort_next_append() { throw std::runtime_error("no SQL transaction in binary journal"); }
};
class BinaryJournal final : public JournalPort {
    Root root_;
    Fd file_;
    off_t valid_size_{};
    U64 sequence_{};
    bool poisoned_{};
    Stamp tail_stamp_{};
public:
    BinaryJournal(Root dir,bool reopen):root_(std::move(dir)),
        file_(reopen ? ([&] {
            auto f=root_.open("journal",true); require(f.has_value(),"journal missing"); return std::move(*f);
        })() : root_.create("journal")) {
        checked(::flock(file_.get(),LOCK_EX|LOCK_NB),"exclusive journal lease");
        if(!reopen) {
            checked(::fsync(file_.get()),"new journal sync");
            root_.flush_parent("journal");
        }
        tail_stamp_=stamp(file_);
    }
    const Root& storage() const override { return root_; }
    std::vector<Wire> load() override {
        auto before=stamp(file_);
        require(before.size > 0 && static_cast<U64>(before.size)<=FILE_LIMIT,"journal missing or bound exceeded");
        std::vector<Wire> frames;
        off_t offset=0;
        while(offset<before.size) {
            std::string header(24,'\0');
            require(read_at(file_,header.data(),header.size(),offset)==header.size(),"torn journal header");
            Wire h{std::move(header)};
            auto len=h.get(), expected=h.get(), seq=h.get();
            require(seq==sequence_+1 && len>0 && len<=JOURNAL_FRAME_LIMIT
                && before.size-offset>=24 && len<=static_cast<U64>(before.size-offset-24),
                "torn or invalid journal frame");
            std::string payload(static_cast<std::size_t>(len),'\0');
            require(read_at(file_,payload.data(),payload.size(),offset+24)==payload.size()
                && crc32(payload)==expected,"journal checksum mismatch");
            offset+=24+static_cast<off_t>(len);
            ++sequence_;
            frames.push_back({std::move(payload)});
        }
        require(stamp(file_)==before,"journal drift during read");
        valid_size_=offset;tail_stamp_=before;
        return frames;
    }
    void append(Wire&& w) override {
        require(!poisoned_ && !w.bytes.empty() && w.bytes.size()<=JOURNAL_FRAME_LIMIT
                && valid_size_+24+static_cast<off_t>(w.bytes.size()) <= static_cast<off_t>(FILE_LIMIT),
                "bounded journal full");
        require(stat_fd(file_).st_size==valid_size_,"journal changed externally");
        require(::lseek(file_.get(),valid_size_,SEEK_SET)==valid_size_,"seek append");
        Wire header; header.put(w.bytes.size()); header.put(crc32(w.bytes)); header.put(sequence_+1);
        poisoned_=true; // uncertain partial frame must never be followed by another append
        write_all(file_,header.bytes.data(),header.bytes.size());
        write_all(file_,w.bytes.data(),w.bytes.size());
        checked(::fsync(file_.get()),"durable frame sync");
        poisoned_=false;
        valid_size_+=24+static_cast<off_t>(w.bytes.size());
        ++sequence_;tail_stamp_=stamp(file_);
    }
    bool unchanged() override {
        try{auto f=root_.open("journal");return !poisoned_&&f&&stamp(file_)==tail_stamp_&&stamp(*f)==tail_stamp_;}
        catch(const std::exception&){return false;}
    }
    U64 size() const override { return static_cast<U64>(valid_size_); }
    U64 file_bytes() const override { return size(); }
};

#ifdef WTE_WITH_SQLITE
#include "wte_sqlite.inc"
#endif
std::unique_ptr<JournalPort> make_journal(Root root,bool reopen,JournalKind kind) {
    if(kind==JournalKind::Binary) return std::make_unique<BinaryJournal>(std::move(root),reopen);
#ifdef WTE_WITH_SQLITE
    return std::make_unique<SqliteJournal>(std::move(root),reopen);
#else
    throw std::runtime_error("SQLite research journal not compiled; provide explicit headers/library");
#endif
}
