// Included only when explicitly linked against an existing sqlite3.
// This is the same Wire/Delta journal, now stored transactionally and indexed.
// No production schema/dependency, arbitrary paths, SQL from agents, or network.
class Statement {
    sqlite3_stmt* stmt_{};
public:
    Statement(sqlite3* db,const char* sql) {
        auto rc=sqlite3_prepare_v2(db,sql,-1,&stmt_,nullptr);
        if(rc!=SQLITE_OK){sqlite3_finalize(stmt_);stmt_=nullptr;throw std::runtime_error("sqlite prepare failed");}
    }
    ~Statement(){sqlite3_finalize(stmt_);}
    Statement(const Statement&)=delete; Statement& operator=(const Statement&)=delete;
    void integer(int i,U64 value) {
        require(value<=static_cast<U64>(std::numeric_limits<sqlite3_int64>::max()),"sqlite integer bound");
        require(sqlite3_bind_int64(stmt_,i,static_cast<sqlite3_int64>(value))==SQLITE_OK,"sqlite bind int");
    }
    void text(int i,const std::string& value) {
        require(sqlite3_bind_text(stmt_,i,value.data(),static_cast<int>(value.size()),SQLITE_TRANSIENT)==SQLITE_OK,"sqlite bind text");
    }
    void blob(int i,const std::string& value) {
        require(sqlite3_bind_blob(stmt_,i,value.data(),static_cast<int>(value.size()),SQLITE_TRANSIENT)==SQLITE_OK,"sqlite bind blob");
    }
    bool row() { auto n=sqlite3_step(stmt_);require(n==SQLITE_ROW||n==SQLITE_DONE,"sqlite step failed");return n==SQLITE_ROW; }
    void done(){require(!row(),"unexpected sqlite row");}
    U64 number(int i) const {
        require(sqlite3_column_type(stmt_,i)==SQLITE_INTEGER && sqlite3_column_int64(stmt_,i)>=0,"sqlite non-integer/negative value");
        return static_cast<U64>(sqlite3_column_int64(stmt_,i));
    }
    std::string string(int i,bool binary=false) const {
        require(sqlite3_column_type(stmt_,i)==(binary?SQLITE_BLOB:SQLITE_TEXT),"sqlite value type mismatch");
        auto n=sqlite3_column_bytes(stmt_,i);require(n>=0&&static_cast<U64>(n)<=JOURNAL_FRAME_LIMIT,"sqlite cell bound");
        const auto* p=static_cast<const char*>(binary?sqlite3_column_blob(stmt_,i):
            static_cast<const void*>(sqlite3_column_text(stmt_,i)));
        return n?std::string(p,static_cast<std::size_t>(n)):std::string();
    }
};
class Db {
    sqlite3* db_{};
public:
    Db(const Root& r,bool readonly=false) {
        auto path=r.fixture_sqlite_path();
        auto rc=sqlite3_open_v2(path.c_str(),&db_,(readonly?SQLITE_OPEN_READONLY:SQLITE_OPEN_READWRITE)
                                 |SQLITE_OPEN_NOFOLLOW|SQLITE_OPEN_FULLMUTEX,nullptr);
        if(rc!=SQLITE_OK){if(db_)sqlite3_close(db_);db_=nullptr;throw std::runtime_error("sqlite open failed code="+std::to_string(rc));}
        sqlite3_busy_timeout(db_,150);
        sqlite3_limit(db_,SQLITE_LIMIT_LENGTH,static_cast<int>(JOURNAL_FRAME_LIMIT+16384));
        try{exec("PRAGMA trusted_schema=OFF");}catch(...){sqlite3_close(db_);db_=nullptr;throw;}
    }
    ~Db(){if(db_)sqlite3_close(db_);}
    Db(const Db&)=delete;Db& operator=(const Db&)=delete;
    sqlite3* get() const{return db_;}
    void exec(const char* sql) {
        require(sqlite3_exec(db_,sql,nullptr,nullptr,nullptr)==SQLITE_OK,"sqlite transaction/pragma failed");
    }
    U64 scalar(const char* sql) {
        Statement q(db_,sql);require(q.row(),"sqlite scalar missing");auto value=q.number(0);require(!q.row(),"sqlite scalar extra");return value;
    }
};
struct IndexedVersion {
    U64 id,mode,bytes,mtime_s,mtime_ns;
    std::string descriptor;
    bool operator==(const IndexedVersion&)const=default;
};
struct FrameMeta {
    U64 kind{},operation{},generation{},reversal{},at{};
    std::string actor,action,state;
    std::map<U64,IndexedVersion> versions;
    std::optional<HostRequest> host;
    std::optional<RecoveryAdmission> recovery;
};
void index_ref(Wire& w,FrameMeta& m) {
    auto begin=w.cursor;
    auto id=w.get();if(!id)return;
    auto mode=w.get();auto time=get_time(w);auto size=w.get();auto sealed=get_stamp(w);
    require(id<(1ULL<<63)&&mode<=0777&&size<=FILE_LIMIT&&size==static_cast<U64>(sealed.size),"invalid version index");
    IndexedVersion v{id,mode,size,static_cast<U64>(time.tv_sec),static_cast<U64>(time.tv_nsec),
        w.bytes.substr(begin,w.cursor-begin)};
    auto [it,inserted]=m.versions.emplace(id,v);require(inserted||it->second==v,"version descriptor mismatch");
}
FrameMeta frame_meta(const Wire& source) {
    Wire w{source.bytes};FrameMeta m;m.host=unwrap_host(w);
    m.kind=w.get();
    auto record=static_cast<Record>(m.kind);
    if(record==Record::Init) {
        for(int i=0;i<6;++i)static_cast<void>(w.get()); // root identities
        auto count=w.get();require(count>0&&count<=4096,"init index bound");
        for(U64 i=0;i<count;++i) {
            static_cast<void>(w.path());index_ref(w,m);static_cast<void>(get_optional_stamp(w));
        }
        m.state="initial";
    } else if(record==Record::Prepared||record==Record::PreparedRebase||record==Record::PreparedNative||record==Record::PreparedExisting) {
        m.operation=w.get();m.generation=w.get();auto mode=w.get();
        if(m.host)require(mode==static_cast<U64>(Intent::Typed),"host journal typed intent required");
        m.actor=w.str();m.action=w.str();m.reversal=w.get();m.at=w.get();m.state="prepared";
        auto count=w.get();require(count>0&&count<=4096,"receipt index bound");
        for(U64 i=0;i<count;++i) {
            static_cast<void>(w.path());index_ref(w,m);index_ref(w,m);
            static_cast<void>(get_optional_stamp(w));static_cast<void>(w.path());static_cast<void>(get_stamp(w));
        }
        if(record==Record::PreparedRebase) {
            static_cast<void>(w.get());auto dependencies=w.get();
            require(dependencies>0&&dependencies<=4096,"rebase dependency bound");
            for(U64 i=0;i<dependencies;++i){
                static_cast<void>(w.path());index_ref(w,m);static_cast<void>(get_optional_stamp(w));static_cast<void>(w.get());
            }
        }
        if(record==Record::PreparedNative)static_cast<void>(get_native(w));
        if(record==Record::PreparedExisting){
            auto n=w.get();require(n>0&&n<=count,"existing before-image index bound");
            for(U64 i=0;i<n;++i){static_cast<void>(w.path());require(hash_shape(w.str()),"invalid existing before-image hash");}
        }
    } else if(record==Record::Committed||record==Record::CommittedWithStaging) {
        m.operation=w.get();m.generation=w.get();m.at=w.get();m.state="committed";
        auto count=w.get();require(count>0&&count<=4096,"terminal index bound");
        for(U64 i=0;i<count;++i) {
            static_cast<void>(w.path());static_cast<void>(w.get());static_cast<void>(get_optional_stamp(w));
        }
        if(record==Record::CommittedWithStaging){
            auto n=w.get();require(n>0&&n<=4096,"terminal staging metadata bound");
            for(U64 i=0;i<n;++i){static_cast<void>(w.path());static_cast<void>(get_stamp(w));}
        }
    } else if(record==Record::RecoveryAdmission) {
        require(!m.host,"recovery admission may not replace original host descriptor");m.recovery=get_recovery(w);const auto& a=*m.recovery;
        m.operation=a.operation;m.generation=a.base;m.actor=a.owner.actor;m.action="recover_continue";m.state="recovery_admitted";m.at=w.get();
    } else if(record==Record::SimpleEvent||record==Record::NativeCheckpoint) {
        m.operation=w.get();m.generation=w.get();m.actor=w.str();m.action=w.str();m.state=w.str();
        m.reversal=w.get();m.at=w.get();if(record==Record::NativeCheckpoint)static_cast<void>(get_native(w));
    } else throw std::runtime_error("sqlite unknown frame kind");
    w.end();
    if(m.host){
        const auto& h=*m.host;
        require(m.operation>0,"invalid host operation");
        if(record!=Record::Committed&&record!=Record::CommittedWithStaging)require(m.actor==h.actor&&m.action==host_action(h)&&m.reversal==host_original(h),"host actor/action/reversal mismatch");
    }
    return m;
}
struct SqlState {
    U64 seq{},generation{},pending{},last{},bytes{};
    bool operator==(const SqlState&)const=default;
    SqlState next(const FrameMeta& m,U64 payload_bytes) const {
        SqlState n=*this;++n.seq;n.bytes+=payload_bytes+24;
        require(n.bytes<=FILE_LIMIT,"sqlite journal bound");
        switch(static_cast<Record>(m.kind)) {
        case Record::Init: require(seq==0,"duplicate sqlite init");break;
        case Record::Prepared:
        case Record::PreparedRebase:
        case Record::PreparedNative:
        case Record::PreparedExisting:
            require(seq>0&&!pending&&m.operation>last&&m.generation==generation,"sqlite prepared CAS mismatch");
            n.pending=n.last=m.operation;break;
        case Record::Committed:
        case Record::CommittedWithStaging:
            require(seq>0&&pending==m.operation&&pending&&m.generation==generation+1,"sqlite terminal CAS mismatch");
            n.generation=m.generation;n.pending=0;break;
        case Record::RecoveryAdmission:
            require(seq>0&&pending==m.operation&&pending&&m.generation==generation&&m.recovery&&m.recovery->prefix_bytes==bytes,"recovery admission CAS mismatch");break;
        case Record::SimpleEvent:
        case Record::NativeCheckpoint:
            require(seq>0&&m.generation==generation&&(m.operation>last
                ||(pending==m.operation&&m.state=="recovery_required")),"sqlite event CAS mismatch");
            n.last=std::max(last,m.operation);break;
        default: throw std::runtime_error("sqlite invalid record");
        }
        return n;
    }
};
SqlState read_sql_state(Db& db) {
    Statement q(db.get(),"SELECT seq,generation,pending,last_operation,logical_bytes FROM journal_state WHERE id=1");
    require(q.row(),"sqlite journal state missing");
    SqlState result{q.number(0),q.number(1),q.number(2),q.number(3),q.number(4)};
    require(!q.row(),"sqlite journal state extra");return result;
}
void bind_state(Statement& q,int i,const SqlState& s) {
    q.integer(i,s.seq);q.integer(i+1,s.generation);q.integer(i+2,s.pending);
    q.integer(i+3,s.last);q.integer(i+4,s.bytes);
}
#include "wte_sqlite_index_pages.inc"
void create_host_index_schema(Db& db){
    db.exec("CREATE TABLE IF NOT EXISTS host_requests(request_id TEXT PRIMARY KEY,operation INTEGER NOT NULL UNIQUE,"
        "generation INTEGER NOT NULL,state TEXT NOT NULL,descriptor BLOB NOT NULL) STRICT;");
}
std::optional<HostIndexEntry> read_host_index_row(Db& db,const std::string& request){
    Statement q(db.get(),"SELECT operation,generation,state,descriptor FROM host_requests WHERE request_id=?");q.text(1,request);
    if(!q.row())return {};
    HostIndexEntry e{parse_host_descriptor(q.string(3,true)),q.number(0),q.number(1),q.string(2)};
    require(e.request.request_id==request&&!q.row(),"host index identity mismatch");return e;
}
void update_host_index(Db& db,const FrameMeta& frame){
    if(!frame.host)return;
    create_host_index_schema(db);const auto& host=*frame.host;
    Statement scope(db.get(),"SELECT descriptor FROM host_requests LIMIT 1");
    if(scope.row()){auto known=parse_host_descriptor(scope.string(0,true));require(known.workspace==host.workspace&&known.subject_kind==host.subject_kind&&known.subject==host.subject,"foreign host SQL scope");require(!scope.row(),"unexpected host index scope rows");}
    if(host.reversal){auto original=read_host_index_row(db,host.reversal->original_request);require(original&&original->operation==host.reversal->original_operation&&original->state=="committed"&&!original->request.reversal&&!original->request.checkpoint,"SQL host reversal original identity mismatch");}
    auto old=read_host_index_row(db,host.request_id);auto next=host_index_next(old,host,frame.operation,frame.generation,frame.state).value();
    if(old){
        Statement q(db.get(),"UPDATE host_requests SET generation=?,state=? WHERE request_id=? AND operation=? AND generation=? AND state=? AND descriptor=?");
        q.integer(1,next.generation);q.text(2,next.state);q.text(3,host.request_id);q.integer(4,old->operation);q.integer(5,old->generation);q.text(6,old->state);q.blob(7,host_descriptor(host));q.done();
    }else{
        Statement q(db.get(),"INSERT INTO host_requests VALUES(?,?,?,?,?)");q.text(1,host.request_id);q.integer(2,next.operation);q.integer(3,next.generation);q.text(4,next.state);q.blob(5,host_descriptor(host));q.done();
    }
    require(sqlite3_changes(db.get())==1,"host index CAS failed");
}
void verify_host_index(Db& db,const HostIndex& expected){
    // Backward-readable old research databases may lack derived host table;
    // only valid if their complete verified journal had no host envelope.
    if(db.scalar("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='host_requests'")==0){require(expected.empty(),"missing host index");return;}
    Statement q(db.get(),"SELECT request_id,operation,generation,state,descriptor FROM host_requests ORDER BY request_id");
    auto want=expected.begin();while(q.row()){
        require(want!=expected.end()&&want->first==q.string(0),"unexpected host SQL index row");
        HostIndexEntry actual{parse_host_descriptor(q.string(4,true)),q.number(1),q.number(2),q.string(3)};
        require(actual==want->second,"host SQL index differs from authoritative frames");++want;
    }
    require(want==expected.end(),"missing host SQL index row");
}
class SqliteJournal final : public JournalPort {
    Root root_;
    Fd lock_;
    std::unique_ptr<Db> db_;
    SqlState state_;
    U64 data_version_{};
    std::pair<dev_t,ino_t> db_identity_{};
    bool poisoned_{},abort_next_{};
    static Fd acquire_file(const Root& root,std::string_view name,bool reopen) {
        if(!reopen)return root.create(std::string(name));
        auto f=root.open(std::string(name),true);require(f.has_value(),"sqlite fixture file missing");return std::move(*f);
    }
    void create_schema() {
        db_->exec("BEGIN IMMEDIATE");
        db_->exec("CREATE TABLE journal_state(id INTEGER PRIMARY KEY CHECK(id=1), seq INTEGER NOT NULL,"
                  "generation INTEGER NOT NULL,pending INTEGER NOT NULL,last_operation INTEGER NOT NULL,"
                  "logical_bytes INTEGER NOT NULL) STRICT;"
                  "INSERT INTO journal_state VALUES(1,0,0,0,0,0);"
                  "CREATE TABLE frames(seq INTEGER PRIMARY KEY,kind INTEGER NOT NULL,operation INTEGER NOT NULL,"
                  "generation INTEGER NOT NULL,actor TEXT NOT NULL,action TEXT NOT NULL,state TEXT NOT NULL,"
                  "reversal INTEGER NOT NULL,event_at INTEGER NOT NULL,payload BLOB NOT NULL,crc INTEGER NOT NULL) STRICT;"
                  "CREATE INDEX frame_operation ON frames(operation,seq);"
                  "CREATE INDEX frame_reversal ON frames(reversal,seq);"
                  "CREATE TABLE versions(id INTEGER PRIMARY KEY,mode INTEGER NOT NULL,bytes INTEGER NOT NULL,"
                  "mtime_s INTEGER NOT NULL,mtime_ns INTEGER NOT NULL,descriptor BLOB NOT NULL) STRICT;");
        db_->exec("COMMIT");
    }
public:
    SqliteJournal(Root root,bool reopen):root_(std::move(root)),lock_(acquire_file(root_,"writer.lock",reopen)) {
        checked(::flock(lock_.get(),LOCK_EX|LOCK_NB),"exclusive sqlite writer/FS lease");
        checked(::fsync(lock_.get()),"sqlite lease sync");root_.flush_parent("writer.lock");
        auto pinned=acquire_file(root_,"journal.sqlite3",reopen);
        auto identity=stamp(pinned);db_identity_={identity.dev,identity.ino};
        // Refuse preexisting redirected SQLite sidecars before library open.
        static_cast<void>(root_.open("journal.sqlite3-wal"));
        static_cast<void>(root_.open("journal.sqlite3-shm"));
        db_=std::make_unique<Db>(root_);
        auto now=root_.open("journal.sqlite3");
        require(now && stamp(*now).dev==identity.dev && stamp(*now).ino==identity.ino,"sqlite DB identity changed");
        {
            Statement mode(db_->get(),"PRAGMA journal_mode=WAL");
            require(mode.row()&&mode.string(0)=="wal"&&!mode.row(),"WAL unsupported");
        }
        db_->exec("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON");
        require(db_->scalar("PRAGMA synchronous")==2&&db_->scalar("PRAGMA foreign_keys")==1,"FULL synchronous unavailable");
        if(!reopen){create_schema();root_.flush_parent("journal.sqlite3");}
        require(sqlite3_db_config(db_->get(),SQLITE_DBCONFIG_DEFENSIVE,1,nullptr)==SQLITE_OK,"sqlite defensive mode");
        state_=read_sql_state(*db_);data_version_=db_->scalar("PRAGMA data_version");
    }
    const Root& storage() const override{return root_;}
    std::vector<Wire> load() override {
        db_->exec("BEGIN");SqlState derived{};std::vector<Wire> frames;std::map<U64,IndexedVersion> versions;HostIndex hosts;
        try {
            auto persisted=read_sql_state(*db_);
            Statement q(db_->get(),"SELECT seq,kind,operation,generation,actor,action,state,reversal,event_at,payload,crc FROM frames ORDER BY seq");
            while(q.row()) {
                Wire w{q.string(9,true)};require(crc32(w.bytes)==q.number(10),"sqlite frame CRC mismatch");
                auto meta=frame_meta(w);derived=derived.next(meta,w.bytes.size());
                if(meta.host)project_host(hosts,*meta.host,meta.operation,meta.generation,meta.state);
                require(derived.seq==q.number(0)&&meta.kind==q.number(1)&&meta.operation==q.number(2)
                    &&meta.generation==q.number(3)&&meta.actor==q.string(4)&&meta.action==q.string(5)
                    &&meta.state==q.string(6)&&meta.reversal==q.number(7)&&meta.at==q.number(8),"sqlite frame index mismatch");
                for(const auto& [id,v]:meta.versions) {
                    auto [it,ok]=versions.emplace(id,v);require(ok||it->second==v,"sqlite version history mismatch");
                }
                frames.push_back(std::move(w));
            }
            require(derived==persisted&&derived.seq>0,"sqlite generation/sequence state mismatch");
            Statement vi(db_->get(),"SELECT id,mode,bytes,mtime_s,mtime_ns,descriptor FROM versions ORDER BY id");
            while(vi.row()) {
                IndexedVersion dbv{vi.number(0),vi.number(1),vi.number(2),vi.number(3),vi.number(4),vi.string(5,true)};
                auto hit=versions.find(dbv.id);
                require(hit!=versions.end()&&hit->second==dbv,"sqlite version index inconsistent");
                versions.erase(hit);
            }
            require(versions.empty(),"sqlite version index missing");
            verify_host_index(*db_,hosts);
            db_->exec("COMMIT");state_=derived;data_version_=db_->scalar("PRAGMA data_version");return frames;
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    void append(Wire&& w) override {
        require(!poisoned_&&!w.bytes.empty()&&w.bytes.size()<=JOURNAL_FRAME_LIMIT,"sqlite journal blocked or frame too large");
        auto m=frame_meta(w);auto next=state_.next(m,w.bytes.size());poisoned_=true;
        db_->exec("BEGIN IMMEDIATE");
        try {
            Statement cas(db_->get(),"UPDATE journal_state SET seq=?,generation=?,pending=?,last_operation=?,logical_bytes=?"
                " WHERE id=1 AND seq=? AND generation=? AND pending=? AND last_operation=? AND logical_bytes=?");
            bind_state(cas,1,next);bind_state(cas,6,state_);cas.done();
            require(sqlite3_changes(db_->get())==1,"sqlite journal CAS failed");
            Statement frame(db_->get(),"INSERT INTO frames VALUES(?,?,?,?,?,?,?,?,?,?,?)");
            frame.integer(1,next.seq);frame.integer(2,m.kind);frame.integer(3,m.operation);
            frame.integer(4,m.generation);frame.text(5,m.actor);frame.text(6,m.action);frame.text(7,m.state);
            frame.integer(8,m.reversal);frame.integer(9,m.at);frame.blob(10,w.bytes);frame.integer(11,crc32(w.bytes));frame.done();
            for(const auto& [id,v]:m.versions) {
                Statement put(db_->get(),"INSERT INTO versions VALUES(?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING");
                put.integer(1,id);put.integer(2,v.mode);put.integer(3,v.bytes);put.integer(4,v.mtime_s);
                put.integer(5,v.mtime_ns);put.blob(6,v.descriptor);put.done();
                Statement verify(db_->get(),"SELECT mode,bytes,mtime_s,mtime_ns,descriptor FROM versions WHERE id=?");
                verify.integer(1,id);
                require(verify.row()&&verify.number(0)==v.mode&&verify.number(1)==v.bytes
                    &&verify.number(2)==v.mtime_s&&verify.number(3)==v.mtime_ns&&verify.string(4,true)==v.descriptor
                    &&!verify.row(),"sqlite immutable version index collision");
            }
            update_host_index(*db_,m);
            if(abort_next_) ::_exit(77); // real uncommitted SQLite transaction crash injection
            db_->exec("COMMIT");
            // SQLite WAL/FULL syncs the transaction; also persist the
            // private directory namespace before acknowledging to Engine.
            root_.flush_parent("journal.sqlite3");
            state_=next;poisoned_=false;
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    bool unchanged() override {
        try{
            auto f=root_.open("journal.sqlite3");
            auto before=db_->scalar("PRAGMA data_version");
            return !poisoned_&&f&&std::pair<dev_t,ino_t>{stamp(*f).dev,stamp(*f).ino}==db_identity_
                &&before==data_version_&&read_sql_state(*db_)==state_
                &&db_->scalar("PRAGMA data_version")==before;
        }catch(const std::exception&){return false;}
    }
    U64 size() const override{return state_.bytes;}
    U64 file_bytes() const override{
        U64 result=0;
        for(const char* name:{"journal.sqlite3","journal.sqlite3-wal","journal.sqlite3-shm"}) {
            auto f=root_.open(name);if(f) result+=metadata(*f).size;
        }
        return result;
    }
    // Owner-maintenance fixture, only invoked by Engine's research-only helper
    // after actual authoritative confirmed state and physical proof validation.
    SqlState fixture_index_head(){require(unchanged(),"derived cache lost writer fence");return state_;}
    DerivedStoreStats fixture_publish_index_pages(const SqlState& expected,const std::map<Path,Head>& heads,bool fault=false){
        require(unchanged()&&state_==expected&&!expected.pending,"derived cache head CAS refused");
        const auto pages=derive_pages_from_verified_heads(heads);
        DerivedStoreStats result{0,pages.pages.size()};
        db_->exec("BEGIN IMMEDIATE");
        try{
            require(read_sql_state(*db_)==expected&&db_->scalar("PRAGMA data_version")==data_version_,"derived cache head changed");
            const auto digest=derive_prefix_digest(*db_,expected,db_identity_);
            create_derived_index_schema(*db_);
            for(const auto& [hash,payload]:pages.pages){
                Statement put(db_->get(),"INSERT INTO derived_index_pages VALUES(?,?) ON CONFLICT(hash) DO NOTHING");
                put.text(1,hash);put.blob(2,payload);put.done();result.added_pages+=sqlite3_changes(db_->get());
                Statement check(db_->get(),"SELECT payload FROM derived_index_pages WHERE hash=?");check.text(1,hash);
                require(check.row()&&check.string(0,true)==payload&&!check.row(),"derived immutable page corrupted");
            }
            // Select from the SAME authoritative state under exact CAS. No
            // update to authoritative journal_state, no new operation/event.
            Statement insert(db_->get(),"INSERT INTO derived_index_roots SELECT seq,generation,pending,last_operation,logical_bytes,?,?"
                " FROM journal_state WHERE id=1 AND seq=? AND generation=? AND pending=? AND last_operation=? AND logical_bytes=?"
                " ON CONFLICT(seq) DO NOTHING");
            insert.text(1,digest);insert.text(2,pages.root);bind_state(insert,3,expected);insert.done();
            require(read_sql_state(*db_)==expected&&verify_derived_index_root(*db_,expected,digest,pages),"derived root CAS failed");
            if(fault)::_exit(77); // only cache txn; underlying operation already confirmed
            db_->exec("COMMIT");root_.flush_parent("journal.sqlite3");return result;
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    bool fixture_verified_index_pages(const std::map<Path,Head>& heads){
        try{
            if(!unchanged()||state_.pending)return false;
            db_->exec("BEGIN");
            bool hit=false;
            try{
                require(read_sql_state(*db_)==state_&&db_->scalar("PRAGMA data_version")==data_version_,"derived cache read fence");
                hit=verify_derived_index_root(*db_,state_,derive_prefix_digest(*db_,state_,db_identity_),derive_pages_from_verified_heads(heads));
                db_->exec("COMMIT");
            }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
            return hit&&unchanged();
        }catch(const std::exception&){return false;} // optional cache never authorizes
    }
    DerivedRootWitness fixture_index_root_witness(const std::map<Path,Head>& heads){
        require(unchanged()&&!state_.pending,"derived root witness unavailable");db_->exec("BEGIN");
        try{
            require(read_sql_state(*db_)==state_&&db_->scalar("PRAGMA data_version")==data_version_,"derived witness read fence");
            DerivedRootWitness witness{state_,derive_prefix_digest(*db_,state_,db_identity_),derive_pages_from_verified_heads(heads)};
            require(verify_derived_index_root(*db_,state_,witness.prefix_digest,witness.pages),"current cache unverified");
            db_->exec("COMMIT");require(unchanged(),"derived witness changed");return witness;
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    void fixture_pin_index_root(const SqlState& expected,const DerivedPinInventory& inventory,const DerivedPin& pin,const std::map<Path,Head>& heads){
        require(unchanged()&&state_==expected&&!state_.pending&&!pin.id.empty()&&pin.id.size()<=128&&inventory.complete&&
            pin.root_seq==expected.seq&&static_cast<U64>(pin.kind)>=1&&static_cast<U64>(pin.kind)<=4,"derived pin review unavailable");
        db_->exec("BEGIN IMMEDIATE");try{
            require(read_sql_state(*db_)==expected&&db_->scalar("PRAGMA data_version")==data_version_,"derived pin head changed");verify_derived_inventory(*db_,inventory);
            auto pages=derive_pages_from_verified_heads(heads);require(pin.root_hash==pages.root&&
                verify_derived_index_root(*db_,expected,derive_prefix_digest(*db_,expected,db_identity_),pages),"derived pin current root unverified");
            Statement put(db_->get(),"INSERT INTO derived_root_pins VALUES(?,?,?,?)");put.text(1,pin.id);put.integer(2,static_cast<U64>(pin.kind));put.integer(3,pin.root_seq);put.text(4,pin.root_hash);put.done();
            require(sqlite3_changes(db_->get())==1,"derived pin duplicate");advance_derived_pin_epoch(*db_,inventory.epoch);
            db_->exec("COMMIT");root_.flush_parent("journal.sqlite3");
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    void fixture_release_index_pin(const SqlState& expected,const DerivedPinInventory& inventory,const DerivedPin& pin,bool exact_host_release){
        // Test host alone supplies the exact reviewed lifecycle receipt (e.g.
        // waitpid of its own controlled child). A bool is NOT production proof.
        require(exact_host_release&&unchanged()&&state_==expected&&!state_.pending,"derived pin release unproved");
        db_->exec("BEGIN IMMEDIATE");try{
            require(read_sql_state(*db_)==expected&&db_->scalar("PRAGMA data_version")==data_version_,"derived release head changed");verify_derived_inventory(*db_,inventory);
            Statement del(db_->get(),"DELETE FROM derived_root_pins WHERE pin_id=? AND kind=? AND root_seq=? AND root_hash=?");
            del.text(1,pin.id);del.integer(2,static_cast<U64>(pin.kind));del.integer(3,pin.root_seq);del.text(4,pin.root_hash);del.done();
            require(sqlite3_changes(db_->get())==1,"derived pin release changed");advance_derived_pin_epoch(*db_,inventory.epoch);
            db_->exec("COMMIT");root_.flush_parent("journal.sqlite3");
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    DerivedGcStats fixture_collect_index_pages(const SqlState& expected,const std::map<Path,Head>& heads,const DerivedPinInventory& inventory,
        const std::vector<DerivedRootWitness>& roots,const std::set<U64>& retire,bool fault=false){
        require(unchanged()&&state_==expected&&!state_.pending&&inventory.complete,"derived GC owner/head/pin fence unavailable");
        db_->exec("BEGIN IMMEDIATE");try{
            require(read_sql_state(*db_)==expected&&db_->scalar("PRAGMA data_version")==data_version_,"derived GC head changed");
            DerivedRootWitness current{expected,derive_prefix_digest(*db_,expected,db_identity_),derive_pages_from_verified_heads(heads)};
            auto stats=collect_derived_page_rows(*db_,expected,current,roots,inventory,retire,db_identity_);
            require(read_sql_state(*db_)==expected&&verify_derived_index_root(*db_,expected,current.prefix_digest,current.pages),"derived GC affected current root");
            if(fault)::_exit(77); // cache-only deletion rolled back; authority untouched
            db_->exec("COMMIT");root_.flush_parent("journal.sqlite3");return stats;
        }catch(...){try{db_->exec("ROLLBACK");}catch(...){}throw;}
    }
    void fixture_abort_next_append() override{abort_next_=true;}
};
