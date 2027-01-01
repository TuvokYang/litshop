// Actual SQLite transaction/CAS and canonical replay of the isolated portable
// retention candidate. In-memory DB only; all file identities/layouts and
// namespace/owner facts below are synthetic. No filesystem or OS mutator.
#include "wte_retention_journal.hpp"
#include <sqlite3.h>
#include <iostream>

namespace {
namespace r=wte::retention;
namespace j=wte::retention::journal;
namespace h=wte::host;
using U64=wte::fs::U64;
void check(bool b,const char* why){if(!b)throw std::runtime_error(why);}
void sql_ok(sqlite3* db,int rc){if(rc!=SQLITE_OK)throw std::runtime_error(sqlite3_errmsg(db));}
class Stmt{
    sqlite3* db_;sqlite3_stmt* q_{};
public:
    Stmt(sqlite3* db,const char* sql):db_(db){sql_ok(db_,sqlite3_prepare_v2(db,sql,-1,&q_,nullptr));}
    ~Stmt(){sqlite3_finalize(q_);}
    Stmt(const Stmt&)=delete;Stmt& operator=(const Stmt&)=delete;
    void number(int i,U64 n){check(n<=static_cast<U64>(std::numeric_limits<sqlite3_int64>::max()),"SQL number bound");sql_ok(db_,sqlite3_bind_int64(q_,i,static_cast<sqlite3_int64>(n)));}
    void text(int i,std::string_view v){check(v.size()<=j::MAX_FRAME_BYTES,"SQL text bound");sql_ok(db_,sqlite3_bind_text(q_,i,v.data(),static_cast<int>(v.size()),SQLITE_TRANSIENT));}
    void blob(int i,std::string_view v){check(v.size()<=j::MAX_FRAME_BYTES,"SQL blob bound");sql_ok(db_,sqlite3_bind_blob(q_,i,v.data(),static_cast<int>(v.size()),SQLITE_TRANSIENT));}
    bool row(){int rc=sqlite3_step(q_);if(rc==SQLITE_ROW)return true;if(rc==SQLITE_DONE)return false;throw std::runtime_error(sqlite3_errmsg(db_));}
    void done(){check(!row(),"unexpected SQL row");}
    U64 number(int i)const{check(sqlite3_column_type(q_,i)==SQLITE_INTEGER,"noninteger SQL value");auto v=sqlite3_column_int64(q_,i);check(v>=0,"negative SQL value");return static_cast<U64>(v);}
    std::string bytes(int i,int kind)const{check(sqlite3_column_type(q_,i)==kind,"SQL value type mismatch");
        auto n=sqlite3_column_bytes(q_,i);auto p=kind==SQLITE_BLOB?static_cast<const char*>(sqlite3_column_blob(q_,i)):reinterpret_cast<const char*>(sqlite3_column_text(q_,i));
        check(n>0&&static_cast<U64>(n)<=j::MAX_FRAME_BYTES&&p,"SQL value bounds");return {p,static_cast<std::size_t>(n)};}
};
enum class Fault{None,BeforeCommit,LostCommitReply};
class LostReply:public std::runtime_error{public:LostReply():std::runtime_error("fixture lost committed reply"){}};
class MemoryJournal{
    sqlite3* db_{};
    j::CapacityLimits fixture_limits_{}; // test-only tighter caps, never larger or persisted
    struct LiveFixtureAttempt{h::Id request;U64 operation{};j::Attempt attempt;};
    std::optional<LiveFixtureAttempt> live_attempt_; // never reconstructed from replay/backup
    void exec(const char* sql){sql_ok(db_,sqlite3_exec(db_,sql,nullptr,nullptr,nullptr));}
    void rollback()noexcept{sqlite3_exec(db_,"ROLLBACK",nullptr,nullptr,nullptr);}
    static void bind_head(Stmt& q,int i,const j::Head& h){q.number(i,h.sequence);q.number(i+1,h.generation);q.number(i+2,h.pending);q.number(i+3,h.last_operation);q.text(i+4,h.prefix);}
    j::Head stored_head()const{
        Stmt q(db_,"SELECT seq,generation,pending,last_operation,prefix FROM head WHERE id=1");
        check(q.row(),"missing head");j::Head h{q.number(0),q.number(1),q.number(2),q.number(3),q.bytes(4,SQLITE_TEXT)};
        check(!q.row(),"duplicate head");return h;
    }
public:
    explicit MemoryJournal(bool initialize=true,j::CapacityLimits limits={}):fixture_limits_(limits){
        check(limits.frames<=j::MAX_FRAMES&&limits.bytes<=j::MAX_LOG_BYTES,"fixture capacity exceeds canonical bounds");
        int rc=sqlite3_open_v2(":memory:",&db_,SQLITE_OPEN_READWRITE|SQLITE_OPEN_CREATE,nullptr);
        if(rc!=SQLITE_OK){if(db_)sqlite3_close(db_);db_=nullptr;throw std::runtime_error("isolated in-memory SQLite unavailable");}
        try{if(initialize){
            exec("CREATE TABLE frames(seq INTEGER PRIMARY KEY, prior TEXT NOT NULL, digest TEXT NOT NULL, body BLOB NOT NULL);"
                 "CREATE TABLE head(id INTEGER PRIMARY KEY CHECK(id=1), seq INTEGER NOT NULL,generation INTEGER NOT NULL,pending INTEGER NOT NULL,last_operation INTEGER NOT NULL,prefix TEXT NOT NULL)");
            Stmt q(db_,"INSERT INTO head VALUES(1,0,0,0,0,?)");q.text(1,j::ZERO_HASH);q.done();
        }}catch(...){sqlite3_close(db_);db_=nullptr;throw;}
    }
    ~MemoryJournal(){if(db_)sqlite3_close(db_);}
    MemoryJournal(const MemoryJournal&)=delete;MemoryJournal& operator=(const MemoryJournal&)=delete;
    MemoryJournal(MemoryJournal&& m)noexcept:db_(std::exchange(m.db_,nullptr)),fixture_limits_(m.fixture_limits_),live_attempt_(std::move(m.live_attempt_)){}
    MemoryJournal& operator=(MemoryJournal&& m)noexcept{if(this!=&m){if(db_)sqlite3_close(db_);db_=std::exchange(m.db_,nullptr);fixture_limits_=m.fixture_limits_;live_attempt_=std::move(m.live_attempt_);}return *this;}
    j::State replay()const{
        j::State state;Stmt q(db_,"SELECT seq,prior,digest,body FROM frames ORDER BY seq");
        while(q.row()){
            auto bytes=q.bytes(3,SQLITE_BLOB);auto f=j::decode(bytes);auto digest=wte::proof::sha256_bytes(bytes);
            check(f.sequence==q.number(0)&&f.previous==q.bytes(1,SQLITE_TEXT)&&digest==q.bytes(2,SQLITE_TEXT),"stored frame digest/identity mismatch");
            state=j::advance(state,f);
            check(j::capacity_fits(state,fixture_limits_),"fixture tighter receipt capacity exhausted");
        }
        check(state.head==stored_head(),"SQLite head differs from authoritative frame replay");return state;
    }
    j::State append(const j::Head& expected,const j::Frame& frame,const std::optional<j::FixturePermit>& permit,Fault fault=Fault::None){
        exec("BEGIN IMMEDIATE");bool committed=false;
        try{
            auto current=replay();
            // Exact SQL CAS even for a stale client: no row matches a
            // different sequence, generation, pending op or prefix.
            {Stmt q(db_,"UPDATE head SET seq=seq WHERE id=1 AND seq=? AND generation=? AND pending=? AND last_operation=? AND prefix=?");bind_head(q,1,expected);q.done();
             check(sqlite3_changes(db_)==1&&current.head==expected,"stale SQL retention CAS");}
            if(std::holds_alternative<j::Genesis>(frame.body))check(!permit,"genesis is isolated setup");
            else{
                check(permit.has_value(),"no current fixture owner review");j::validate_fixture_permit(current,frame,*permit);
                if(!std::holds_alternative<j::Prepared>(frame.body)&&!std::holds_alternative<j::Recovery>(frame.body)){
                    const auto& pending=*current.pending;
                    check(live_attempt_&&live_attempt_->request==pending.plan.request&&live_attempt_->operation==pending.plan.operation&&
                        live_attempt_->attempt.actor==pending.recorded.actor&&live_attempt_->attempt.review==pending.recorded.review&&live_attempt_->attempt.digest==pending.recorded.digest,
                        "replayed approval is not a live fixture owner attempt");
                }
            }
            auto next=j::advance(current,frame);auto bytes=j::encode(frame);
            check(j::capacity_fits(next,fixture_limits_),"fixture tighter receipt capacity exhausted");
            {Stmt q(db_,"INSERT INTO frames VALUES(?,?,?,?)");q.number(1,frame.sequence);q.text(2,frame.previous);q.text(3,next.head.prefix);q.blob(4,bytes);q.done();}
            {Stmt q(db_,"UPDATE head SET seq=?,generation=?,pending=?,last_operation=?,prefix=? WHERE id=1 AND seq=? AND generation=? AND pending=? AND last_operation=? AND prefix=?");
             bind_head(q,1,next.head);bind_head(q,6,expected);q.done();check(sqlite3_changes(db_)==1,"retention head CAS changed");}
            if(fault==Fault::BeforeCommit)throw std::runtime_error("fixture rollback after frame+head writes");
            exec("COMMIT");committed=true;
            if(std::holds_alternative<j::Prepared>(frame.body)||std::holds_alternative<j::Recovery>(frame.body)){
                const auto& p=*next.pending;live_attempt_=LiveFixtureAttempt{p.plan.request,p.plan.operation,p.recorded};
            }else if(std::holds_alternative<j::Terminal>(frame.body)||std::holds_alternative<j::Held>(frame.body)){live_attempt_.reset();}
            if(fault==Fault::LostCommitReply){live_attempt_.reset();throw LostReply();}
            return next;
        }catch(...){if(!committed)rollback();throw;}
    }
    MemoryJournal snapshot_reopen(){
        // Real SQLite backup into a different in-memory connection, then
        // strict replay. Not file persistence or process/power-loss proof.
        MemoryJournal other(false,fixture_limits_);auto* b=sqlite3_backup_init(other.db_,"main",db_,"main");check(b!=nullptr,"backup init");
        int step=sqlite3_backup_step(b,-1),finish=sqlite3_backup_finish(b);check(step==SQLITE_DONE&&finish==SQLITE_OK,"backup failed");return other;
    }
    void fixture_corrupt_frame(U64 sequence){
        Stmt q(db_,"UPDATE frames SET body=x'0001' WHERE seq=?");q.number(1,sequence);q.done();check(sqlite3_changes(db_)==1,"fixture tamper row missing");
    }
    // Test-only malicious bypass, valid canonical bytes+rehash but illegal
    // transition. Demonstrates replay is not equivalent to trusting hashes
    // or the materialized head table. Never used by append.
    void fixture_inject_frame(const j::Frame& f){
        auto bytes=j::encode(f);
        Stmt q(db_,"INSERT INTO frames VALUES(?,?,?,?)");q.number(1,f.sequence);q.text(2,f.previous);q.text(3,wte::proof::sha256_bytes(bytes));q.blob(4,bytes);q.done();
    }
};

h::Id id(U64 v){h::Id x{};for(unsigned i=0;i<8;++i)x[i]=static_cast<std::uint8_t>((v>>(8*i))&255);return x;}
h::Digest hash(std::string_view v){auto text=wte::proof::sha256_bytes(v);h::Digest out{};auto n=[](char c){return static_cast<unsigned>(c>='a'?c-'a'+10:c-'0');};for(std::size_t i=0;i<out.size();++i)out[i]=static_cast<std::uint8_t>(n(text[2*i])*16+n(text[2*i+1]));return out;}
std::string witness(std::string_view v){return wte::proof::sha256_bytes(v);}
h::Binding owner(U64 actor,U64 epoch){
    return {h::Subject::Study,id(1),id(2),id(actor),id(actor+100),id(actor+200),id(actor+300),7,8,epoch};
}
h::VersionRef version(U64 i,std::string_view bytes,std::string_view metadata="synthetic supported metadata"){
    return {id(i),hash(bytes),hash(metadata),bytes.size()};
}
r::Object object(const h::VersionRef& v,U64 inode,wte::fs::Host platform=wte::fs::Host::Linux){
    return {{{platform,{7,0},{inode,0}},v.bytes,0600,{1,0},{1,0}},j::hex(v.sha256),j::hex(v.metadata_digest)};
}
r::Object moved_object(r::Object o){o.stamp.changed={2,0};return o;}
j::PathPlan path(std::string name,std::optional<h::VersionRef> before,std::optional<h::VersionRef> after,U64 rev,j::Disposition disposition,r::Primitive primitive,U64 seed,wte::fs::Host platform=wte::fs::Host::Linux){
    auto b=before?std::optional<r::Object>{object(*before,seed*10+1,platform)}:std::nullopt;
    auto a=after?std::optional<r::Object>{object(*after,seed*10+2,platform)}:std::nullopt;
    auto slot=[&](U64 n){return j::SlotBinding{{platform,{7,0},{100,0}},id(seed*10+n)};};
    return {{std::move(name),before,after,rev,h::FileClass::Protected},disposition,{primitive,b,a},slot(3),slot(4),slot(5),
        {b?r::present(*b):r::Slot{},a?r::present(*a):r::Slot{},{}},witness("synthetic prepared sync witness")};
}
r::Layout gap(const j::PathPlan& p){return {{},r::present(*p.physical.after),r::present(moved_object(*p.physical.before))};}
r::Layout after(const j::PathPlan& p){
    const auto& plan=p.physical;
    switch(plan.method){
        case r::Primitive::InstallAbsent:return {r::present(moved_object(*plan.after)),{},{}};
        case r::Primitive::SwapReplace:return {r::present(moved_object(*plan.after)),r::present(moved_object(*plan.before)),{}};
        case r::Primitive::RetainThenInstall:return {r::present(moved_object(*plan.after)),{},r::present(moved_object(*plan.before))};
        case r::Primitive::RetainDelete:return {{},{},r::present(moved_object(*plan.before))};
    }
    throw std::runtime_error("unknown fixture method");
}
j::Frame frame(const j::State& s,j::Body body){return {s.head.sequence+1,s.head.prefix,std::move(body)};}
j::Prepared prepare(const j::State& s,const h::Binding& b,U64 request,U64 review,std::vector<j::PathPlan> paths,j::Direction direction=j::Direction::Forward,std::optional<j::Original> reverse={}){
    for(auto& x:paths)if(x.disposition==j::Disposition::Tracked){
        const auto& current=s.paths.at(x.change.relative_path);x.physical.before=current.live;x.initial.live=current.live?r::present(*current.live):r::Slot{};
    }
    j::Prepared p{b,id(request),id(review),s.head.last_operation+1,s.head.generation,direction,std::move(reverse),std::move(paths),s.head.prefix,{}};
    p.review_digest=j::review_digest(p);return p;
}
j::Recovery review_recovery(const j::State& s,const h::Binding& b,U64 review,std::vector<j::Observation> observations){
    const auto& p=s.pending->plan;j::Recovery r{b,p.request,id(review),p.operation,p.review_digest,std::move(observations),s.head.prefix,{}};
    r.review_digest=j::review_digest(r);return r;
}
j::FixturePermit permit(const j::State& s,const j::Frame& f){
    if(auto* p=std::get_if<j::Prepared>(&f.body))return {p->origin,p->request,p->review,p->review_digest,s.head,true,true};
    if(auto* r=std::get_if<j::Recovery>(&f.body))return {r->actor,r->request,r->review,r->review_digest,s.head,true,true};
    check(s.pending.has_value(),"fixture attempt absent");const auto& p=*s.pending;
    return {p.recorded.actor,p.plan.request,p.recorded.review,p.recorded.digest,s.head,true,true};
}
j::Step step(const j::State& s,U64 index,r::Position phase,r::Layout observed,j::StepKind kind=j::StepKind::OwnedObservation){
    const auto& p=*s.pending;return {p.recorded.actor,p.plan.request,p.recorded.review,p.plan.operation,index,p.paths.at(static_cast<std::size_t>(index)).sequence,
        p.plan.review_digest,kind,phase,std::move(observed),witness("synthetic independently synced step")};
}
std::vector<j::Observation> observations(const j::State& s){
    std::vector<j::Observation> result;for(const auto& x:s.pending->paths)result.push_back({x.sequence,x.last.exact_layout});return result;
}
j::Terminal terminal(const j::State& s){
    const auto& p=*s.pending;return {p.recorded.actor,p.plan.request,p.recorded.review,p.plan.operation,p.plan.review_digest,observations(s),witness("synthetic terminal sync")};
}
j::State append(MemoryJournal& db,const j::State& s,j::Body b){auto f=frame(s,std::move(b));return db.append(s.head,f,permit(s,f));}
template<class F>void reject(F&& f,const char* why){bool denied=false;try{f();}catch(const std::exception&){denied=true;}check(denied,why);}
j::State finish(MemoryJournal& db,j::State s){
    auto n=s.pending->paths.size();
    for(U64 i=0;i<n;++i){auto p=s.pending->plan.paths.at(static_cast<std::size_t>(i));
        if(p.physical.method==r::Primitive::RetainThenInstall)s=append(db,s,step(s,i,r::Position::GapRetained,gap(p)));
        s=append(db,s,step(s,i,r::Position::After,after(p)));
    }
    return append(db,s,terminal(s));
}
void reviewed_forward_recovery_undo_redo(){
    MemoryJournal db;auto a=owner(3,9),b=owner(4,10),c=owner(5,11);
    const auto original=version(10,"before"),replacement=version(11,"after"),existing=version(12,"old ordinary result explicitly reviewed");
    auto empty=db.replay();j::Genesis g{a,{wte::fs::Host::Linux,{7,0},{99,0}},{{"source",original,object(original,700)}}};
    auto s=db.append(empty.head,frame(empty,g),{});check(s.head.sequence==1&&s.head.generation==0,"genesis");
    auto ordinary=path("generated",{},version(50,"ordinary generated"),0,j::Disposition::OrdinaryOutput,r::Primitive::InstallAbsent,60);
    auto rejected=prepare(s,a,90,91,{ordinary});auto rejected_frame=frame(s,rejected);
    reject([&]{static_cast<void>(db.append(s.head,rejected_frame,permit(s,rejected_frame)));},"ordinary generated output admitted");
    check(db.replay().head==s.head&&!db.replay().paths.contains("generated"),"ordinary output polluted head");
    auto p=prepare(s,a,100,101,{path("old-output",existing,{},0,j::Disposition::ReviewedExisting,r::Primitive::RetainDelete,70),
        path("source",original,replacement,0,j::Disposition::Tracked,r::Primitive::RetainThenInstall,71)});
    auto same_bytes_foreign=p;same_bytes_foreign.paths[1].physical.before=object(original,999);same_bytes_foreign.paths[1].initial.live=r::present(*same_bytes_foreign.paths[1].physical.before);
    same_bytes_foreign.review_digest=j::review_digest(same_bytes_foreign);
    reject([&]{static_cast<void>(append(db,s,same_bytes_foreign));},"tracked same-byte foreign inode admitted");
    auto stale=s;auto prepared_frame=frame(s,p);s=db.append(s.head,prepared_frame,permit(s,prepared_frame));
    check(s.head.generation==0&&s.head.pending==1&&s.completed.empty()&&s.paths.size()==1,"prepared advanced generation/adopted existing early");
    reject([&]{static_cast<void>(db.append(stale.head,prepared_frame,permit(stale,prepared_frame)));},"stale SQL CAS accepted");
    auto early=terminal(s);reject([&]{static_cast<void>(append(db,s,early));},"terminal without durable steps");
    auto delete_layout=after(p.paths[0]);s=append(db,s,step(s,0,r::Position::After,delete_layout));
    // The second operation's synthetic namespace moved to gap, but no
    // step frame was committed. Recovery observes it after DB backup.
    auto gap_layout=gap(p.paths[1]);auto final_layout=after(p.paths[1]);
    db=db.snapshot_reopen();s=db.replay();check(s.pending->paths[1].last.phase==r::Position::Before&&s.head.generation==0,"replay guessed unrecorded syscall");
    auto inferred=step(s,1,r::Position::GapRetained,gap_layout);
    reject([&]{static_cast<void>(append(db,s,inferred));},"replayed approval silently recreated live attempt");
    auto observed=observations(s);observed[1].layout=gap_layout;
    auto skip=observed;skip[1].layout=final_layout;
    reject([&]{static_cast<void>(append(db,s,review_recovery(s,b,102,skip)));},"recovery admitted skipped gap");
    auto old=review_recovery(s,a,102,observed);reject([&]{static_cast<void>(append(db,s,old));},"old actor epoch recovered");
    auto recovery=review_recovery(s,b,102,observed);auto rf=frame(s,recovery);auto rp=permit(s,rf);
    rp.current_guard=false;reject([&]{static_cast<void>(db.append(s.head,rf,rp));},"revoked fresh review accepted");
    rp=permit(s,rf);reject([&]{static_cast<void>(db.append(s.head,rf,rp,Fault::BeforeCommit));},"injected SQL rollback absent");
    check(db.replay().head==s.head&&!db.replay().pending->recovery_observed,"rolled-back admission escaped CAS");
    s=db.append(s.head,rf,rp);check(s.pending->recorded.actor==b&&s.pending->plan.origin==a,"recovery overwrote original actor");
    auto forget=observations(s);reject([&]{static_cast<void>(append(db,s,review_recovery(s,c,103,forget)));},"new review forgot prior observed gap");
    auto wrong=step(s,1,r::Position::GapRetained,gap_layout);reject([&]{static_cast<void>(append(db,s,wrong));},"already observed syscall rerun");
    s=append(db,s,step(s,1,r::Position::GapRetained,gap_layout,j::StepKind::RecoveredObservation));
    auto forged=step(s,1,r::Position::After,final_layout,j::StepKind::RecoveredObservation);
    reject([&]{static_cast<void>(append(db,s,forged));},"fresh-review receipt reused for new syscall");
    auto retained_drift=final_layout;retained_drift.retained.object->stamp.changed={3,0};
    reject([&]{static_cast<void>(append(db,s,step(s,1,r::Position::After,retained_drift)));},"untouched retained gap object ctime drift admitted");
    auto drift_observed=observations(s);drift_observed[1].layout=retained_drift;
    reject([&]{static_cast<void>(append(db,s,review_recovery(s,c,104,drift_observed)));},"fresh recovery admitted untouched retained gap drift");
    s=append(db,s,step(s,1,r::Position::After,final_layout));
    auto drift=terminal(s);drift.current[1].layout.retained.object->stamp.changed={3,0};reject([&]{static_cast<void>(append(db,s,drift));},"stale recorded retained object's ctime accepted");
    auto tf=frame(s,terminal(s));bool lost=false;
    try{static_cast<void>(db.append(s.head,tf,permit(s,tf),Fault::LostCommitReply));}catch(const LostReply&){lost=true;}
    check(lost,"actual SQLite commit reply loss not simulated");
    db=db.snapshot_reopen();s=db.replay();const auto saved=s.completed.at(p.request);
    check(s.head.generation==1&&s.head.pending==0&&s.completed.size()==1&&saved.plan==p&&saved.terminal_actor==b&&
        s.paths.at("source").version==replacement&&!s.paths.at("old-output").version&&!s.paths.contains("generated"),"original terminal lost/split");
    std::cout<<"PASS SQLite CAS/rollback/one pending operation; fresh recovery observes only immediate gap; exact terminal, original/recovery actor and lost-reply replay, ordinary output excluded\n";
    auto ref=j::Original{p.request,p.operation,saved.terminal_digest};
    auto undo=prepare(s,c,200,201,{path("old-output",{},existing,1,j::Disposition::Tracked,r::Primitive::InstallAbsent,80),
        path("source",replacement,original,1,j::Disposition::Tracked,r::Primitive::SwapReplace,81)},j::Direction::Undo,ref);
    auto forged_ref=undo;forged_ref.reverses->terminal_digest=witness("other terminal");forged_ref.review_digest=j::review_digest(forged_ref);
    reject([&]{static_cast<void>(append(db,s,forged_ref));},"foreign original terminal accepted");
    s=append(db,s,undo);s=finish(db,s);
    check(s.head.generation==2&&s.completed.at(p.request).undone&&s.paths.at("old-output").version==existing&&s.paths.at("source").version==original&&
        s.completed.at(p.request).plan==p&&s.completed.at(p.request).terminal_digest==saved.terminal_digest,"undo changed original immutable plan/refs");
    auto duplicate=prepare(s,a,202,203,{path("old-output",{},existing,2,j::Disposition::Tracked,r::Primitive::InstallAbsent,82),
        path("source",replacement,original,2,j::Disposition::Tracked,r::Primitive::SwapReplace,83)},j::Direction::Undo,ref);
    reject([&]{static_cast<void>(append(db,s,duplicate));},"second undo admitted");
    auto redo=prepare(s,b,204,205,{path("old-output",existing,{},2,j::Disposition::Tracked,r::Primitive::RetainDelete,84),
        path("source",original,replacement,2,j::Disposition::Tracked,r::Primitive::SwapReplace,85)},j::Direction::Redo,ref);
    s=append(db,s,redo);s=finish(db,s);
    check(s.head.generation==3&&!s.completed.at(p.request).undone&&s.paths.at("source").version==replacement&&!s.paths.at("old-output").version&&
        s.completed.at(undo.request).plan.reverses==ref&&s.completed.at(redo.request).plan.reverses==ref,"redo immutable refs/provenance");
    // ABA: another pair of reviewed operations returns the same version ID,
    // but the exact path revision is no longer the original's last effect.
    auto away=prepare(s,a,300,301,{path("source",replacement,original,3,j::Disposition::Tracked,r::Primitive::SwapReplace,86)});
    s=append(db,s,away);s=finish(db,s);
    auto back=prepare(s,a,302,303,{path("source",original,replacement,4,j::Disposition::Tracked,r::Primitive::SwapReplace,87)});
    s=append(db,s,back);s=finish(db,s);
    auto aba=prepare(s,c,304,305,{path("old-output",{},existing,3,j::Disposition::Tracked,r::Primitive::InstallAbsent,88),
        path("source",replacement,original,5,j::Disposition::Tracked,r::Primitive::SwapReplace,89)},j::Direction::Undo,ref);
    reject([&]{static_cast<void>(append(db,s,aba));},"same-ref path ABA accepted");
    db=db.snapshot_reopen();auto reopened=db.replay();
    check(reopened.head==s.head&&reopened.paths==s.paths&&reopened.completed.size()==5&&!reopened.paths.contains("generated")&&reopened.completed.at(p.request).plan==p,"same-journal replay after reversal ABA");
    std::cout<<"PASS reviewed Undo/Redo are new same-journal operations referencing original terminal/version IDs; same-ref ABA refused, original provenance preserved\n";
}
void held_and_tamper(){
    // Same physical state contract is tested with synthetic NTFS/APFS
    // identities, NOT actual native platform filesystem acceptance.
    for(auto platform:{wte::fs::Host::Windows,wte::fs::Host::Darwin}){
        MemoryJournal db;auto a=owner(3,9),b=owner(4,10);auto old=version(10,"before"),next=version(11,"after");
        auto empty=db.replay();auto s=db.append(empty.head,frame(empty,j::Genesis{a,{platform,{7,0},{99,0}},{{"source",old,object(old,700,platform)}}}),{});
        auto p=prepare(s,a,100,101,{path("source",old,next,0,j::Disposition::Tracked,r::Primitive::RetainThenInstall,80,platform)});
        s=append(db,s,p);
        auto forged=step(s,0,r::Position::After,after(p.paths[0]));auto illegitimate=frame(s,forged);
        auto corrupted=db.snapshot_reopen();corrupted.fixture_inject_frame(illegitimate);
        reject([&]{static_cast<void>(corrupted.replay());},"rehash-valid illegal skipped phase replayed");
        auto torn=db.snapshot_reopen();torn.fixture_corrupt_frame(2);reject([&]{static_cast<void>(torn.replay());},"corrupt frame accepted");
        auto raw=j::encode(frame(s,terminal(s)));raw.push_back('x');reject([&]{static_cast<void>(j::decode(raw));},"trailing wire accepted");
        // Retained same bytes but distinct object + exact stage: foreign
        // object is held and cannot be blessed as the reviewed original.
        auto foreign=object(old,999,platform);auto layout=r::Layout{{},r::present(*p.paths[0].physical.after),r::present(moved_object(foreign))};
        j::Held hld{a,p.request,p.review,p.operation,0,s.pending->paths[0].sequence,p.review_digest,r::Position::ConflictHeld,layout};
        s=append(db,s,hld);check(s.pending->held==hld&&s.head.pending==1&&s.head.generation==0&&s.completed.empty(),"conflict-held became successful terminal");
        reject([&]{static_cast<void>(append(db,s,terminal(s)));},"held published");
        auto obs=observations(s);reject([&]{static_cast<void>(append(db,s,review_recovery(s,b,102,obs)));},"held auto-recovered");
        db=db.snapshot_reopen();s=db.replay();check(s.pending->held==hld&&s.paths.at("source").version==old&&s.head.generation==0&&
            s.immutable_refs.size()==2&&s.immutable_refs.at(old.version)==old&&s.immutable_refs.at(next.version)==next,
            "held evidence or reviewed immutable refs lost");
    }
    std::cout<<"PASS unknown/foreign retained identities freeze same pending operation; canonical malformed and rehashed illegal step rejected on actual SQLite replay (synthetic Windows/macOS identities)\n";
}

void receipt_capacity(){
    const auto a=owner(3,9),b=owner(4,10),c=owner(5,11),d=owner(6,12);
    const auto before=version(10,"before"),replacement=version(11,"after");
    const auto genesis=j::Genesis{a,{wte::fs::Host::Linux,{7,0},{99,0}},{{"source",before,object(before,700)}}};
    const j::State empty{};
    const auto baseline=j::advance(empty,frame(empty,genesis));
    const auto plan=prepare(baseline,a,100,101,{path("source",before,replacement,0,
        j::Disposition::Tracked,r::Primitive::RetainThenInstall,80)});
    const auto prepared=j::advance(baseline,frame(baseline,plan));
    const auto reserve=j::remaining_receipts(prepared);
    check(reserve.frames==2+j::MAX_RECOVERY_REVIEWS+2&&reserve.bytes>0,"two-step+fresh+terminal+held reservation");
    const j::CapacityLimits exact{prepared.head.sequence+reserve.frames,prepared.logical_bytes+reserve.bytes};
    check(j::capacity_fits(prepared,exact)&&
        !j::capacity_fits(prepared,{exact.frames-1,exact.bytes})&&
        !j::capacity_fits(prepared,{exact.frames,exact.bytes-1})&&
        !j::capacity_fits(prepared,{j::MAX_FRAMES+1,j::MAX_LOG_BYTES}),"independent inclusive capacity edges");
    // Pure counter-only boundary probe for the real canonical cap, not
    // a fabricated replayable prefix. Both limits must hold simultaneously.
    auto boundary=prepared;
    boundary.head.sequence=j::MAX_FRAMES-reserve.frames;
    boundary.logical_bytes=j::MAX_LOG_BYTES-reserve.bytes;
    check(j::capacity_fits(boundary),"canonical maxima inclusive");
    ++boundary.head.sequence;check(!j::capacity_fits(boundary),"canonical frame reservation overflow");
    --boundary.head.sequence;++boundary.logical_bytes;
    check(!j::capacity_fits(boundary),"canonical logical-byte reservation overflow");
    // Same canonical predicate, actual smaller SQLite fixture limits
    // (not a changed v2 wire format). Rejected admission cannot append
    // even when the Prepared frame itself fits both remaining caps.
    for(const auto limit:{j::CapacityLimits{exact.frames-1,exact.bytes},j::CapacityLimits{exact.frames,exact.bytes-1}}){
        MemoryJournal db(true,limit);
        auto s=db.append(empty.head,frame(empty,genesis),{});
        const auto pf=frame(s,plan);
        bool capacity_denied=false;
        try{static_cast<void>(db.append(s.head,pf,permit(s,pf)));}
        catch(const std::exception& e){capacity_denied=std::string_view(e.what())=="fixture tighter receipt capacity exhausted";}
        check(capacity_denied,"prepare must reserve future receipts, not just itself");
        auto unchanged=db.replay();check(unchanged.head==s.head&&unchanged.logical_bytes==s.logical_bytes&&
            !unchanged.pending&&unchanged.paths==s.paths&&unchanged.completed.empty(),"capacity denial mutated SQLite history");
        auto reopened=db.snapshot_reopen();check(reopened.replay().head==s.head,"capacity denial escaped reopen");
        // Valid encoded hash cannot override the tested capacity policy.
        reopened.fixture_inject_frame(pf);
        bool replay_denied=false;
        try{static_cast<void>(reopened.replay());}
        catch(const std::exception& e){replay_denied=std::string_view(e.what())=="fixture tighter receipt capacity exhausted";}
        check(replay_denied,"validly encoded over-reserved prepare replayed");
    }
    std::cout<<"PASS actual SQLite capacity preflight, exact independent frame/byte thresholds, no append/rollback and rehashed over-budget replay refusal\n";

    // Both recovery reviews are admitted with exact current observation.
    // Budget remains reserved across real SQLite backup/reopen; loss of
    // all live approvals after the second review cannot invent a third.
    auto exhaust_recovery=[&](){
        MemoryJournal db(true,exact);
        auto s=db.append(empty.head,frame(empty,genesis),{});
        s=append(db,s,plan);
        check(j::remaining_receipts(s)==reserve,"prepared reserve differs");
        db=db.snapshot_reopen();s=db.replay();
        auto rr=review_recovery(s,b,102,observations(s));auto rf=frame(s,rr);
        reject([&]{static_cast<void>(db.append(s.head,rf,permit(s,rf),Fault::BeforeCommit));},"recovery SQL rollback");
        auto unchanged=db.replay();check(unchanged.head==s.head&&j::remaining_receipts(unchanged)==reserve,
            "rollback consumed recovery reserve");
        s=db.append(s.head,rf,permit(s,rf));
        check(j::remaining_receipts(s).frames==reserve.frames-1,"one bounded review consumed");
        db=db.snapshot_reopen();s=db.replay();
        s=append(db,s,review_recovery(s,c,103,observations(s)));
        check(j::remaining_receipts(s).frames==4,"steps and terminal/held still reserved");
        auto reopened=db.snapshot_reopen();auto recovered=reopened.replay();
        auto over=review_recovery(recovered,d,104,observations(recovered));
        bool exhausted=false;
        try{static_cast<void>(append(reopened,recovered,over));}
        catch(const std::exception& e){exhausted=std::string_view(e.what())=="finite fresh recovery receipt budget exhausted; retain pending";}
        auto still=reopened.replay();check(exhausted&&still.head==recovered.head&&still.pending&&
            still.pending->plan==plan&&still.pending->recorded.actor==c&&still.completed.empty()&&still.head.generation==0,
            "exhausted recovery fabricated retirement/approval");
        reject([&]{static_cast<void>(append(reopened,still,step(still,0,r::Position::GapRetained,gap(plan.paths[0]))));},
            "past durable receipt reconstructed live owner after exhausted recovery");
        // Original connection actually retains current second owner and
        // can append a legitimate receipt. Test separate terminal/held
        // branches below, not a replayed approval in the reopened copy.
        return std::pair{std::move(db),std::move(s)};
    };
    {
        auto [db,s]=exhaust_recovery();
        auto gf=frame(s,step(s,0,r::Position::GapRetained,gap(plan.paths[0])));
        reject([&]{static_cast<void>(db.append(s.head,gf,permit(s,gf),Fault::BeforeCommit));},"step SQL rollback");
        check(db.replay().head==s.head&&j::remaining_receipts(db.replay()).frames==4,"rolled-back step consumed receipt space");
        s=db.append(s.head,gf,permit(s,gf));
        check(j::remaining_receipts(s).frames==3,"gap leaves second step and both final receipts");
        s=append(db,s,step(s,0,r::Position::After,after(plan.paths[0])));
        check(j::remaining_receipts(s).frames==2,"after retains terminal/held space");
        s=append(db,s,terminal(s));
        check(j::remaining_receipts(s)==j::ReceiptReserve{}&&s.head.generation==1&&s.head.pending==0&&
            s.completed.at(plan.request).terminal_actor==c&&db.snapshot_reopen().replay().head==s.head,"terminal space missing after bounded recovery");
    }
    {
        auto [db,s]=exhaust_recovery();
        auto conflict=plan.paths[0].initial;
        conflict.retained=r::present(object(before,999));
        const j::Held hld{c,plan.request,s.pending->recorded.review,plan.operation,0,s.pending->paths[0].sequence,
            plan.review_digest,r::Position::NameConflict,conflict};
        s=append(db,s,hld);
        check(j::remaining_receipts(s)==j::ReceiptReserve{}&&s.pending->held==hld&&s.head.generation==0&&
            s.head.pending==plan.operation&&s.completed.empty()&&db.snapshot_reopen().replay().pending->held==hld,
            "held space missing after bounded recovery; no terminal must appear");
    }
    std::cout<<"PASS finite recovery reservation survives SQLite rollback/reopen; no replayed approval; exact remaining steps and terminal OR durable held receipt preserved\n";
}

void exact_metadata_and_immutable_refs(){
    // Synthetic metadata-only edit: identical content bytes, independent
    // supported metadata commitments, immutable before/after version IDs.
    const auto a=owner(3,9),b=owner(4,10);
    const auto original=version(10,"unchanged payload","metadata A"),updated=version(11,"unchanged payload","metadata B");
    check(original.sha256==updated.sha256&&original.metadata_digest!=updated.metadata_digest,"fixture metadata-only edit");
    MemoryJournal db;const auto empty=db.replay();
    auto g=j::Genesis{a,{wte::fs::Host::Linux,{7,0},{99,0}},{{"source",original,object(original,700)}}};
    // Same ID with a different full ref, even inside one Genesis frame.
    auto bad_genesis=g;auto reused=original;reused.metadata_digest=updated.metadata_digest;
    bad_genesis.protected_heads.push_back({"z-other",reused,object(reused,701)});
    reject([&]{static_cast<void>(db.append(empty.head,frame(empty,bad_genesis),{}));},"rebound genesis immutable ID");
    check(db.replay().head==empty.head&&db.replay().immutable_refs.empty(),"rejected genesis leaked ref");
    auto s=db.append(empty.head,frame(empty,g),{});
    auto p=prepare(s,a,100,101,{path("source",original,updated,0,j::Disposition::Tracked,r::Primitive::RetainThenInstall,80)});
    auto bad=p;bad.paths[0].physical.after->metadata_hash=j::hex(original.metadata_digest);
    bad.paths[0].initial.stage=r::present(*bad.paths[0].physical.after);bad.review_digest=j::review_digest(bad);
    auto rejected=frame(s,bad);
    reject([&]{static_cast<void>(db.append(s.head,rejected,permit(s,rejected)));},"stage metadata not bound to version ref");
    auto forged_replay=db.snapshot_reopen();forged_replay.fixture_inject_frame(rejected);
    reject([&]{static_cast<void>(forged_replay.replay());},"rehash-valid metadata mismatch accepted in replay");
    // A v1 frame never supplies metadata evidence. No implicit upgrade by
    // copying a ref's claimed metadata into the physical observation.
    auto old_wire=j::encode(frame(s,p));
    const auto version_offset=8+std::string_view("WTE-RETENTION-CANDIDATE").size();
    check(old_wire.at(version_offset)==2,"fixture current v2 codec");old_wire.at(version_offset)=1;
    reject([&]{static_cast<void>(j::decode(old_wire));},"legacy v1 decoded as metadata-aware");
    auto pf=frame(s,p);
    reject([&]{static_cast<void>(db.append(s.head,pf,permit(s,pf),Fault::BeforeCommit));},"prepare registry SQL rollback");
    check(db.replay().head==s.head&&db.replay().immutable_refs.size()==1&&!db.replay().immutable_refs.contains(updated.version),
        "rolled-back prepare leaked immutable ref");
    s=db.append(s.head,pf,permit(s,pf));
    check(s.immutable_refs.size()==2&&s.immutable_refs.at(updated.version)==updated,"exact durable prepared ref missing");
    auto real_gap=gap(p.paths[0]);auto false_gap=real_gap;
    false_gap.retained.object->metadata_hash=j::hex(updated.metadata_digest);
    reject([&]{static_cast<void>(append(db,s,step(s,0,r::Position::GapRetained,false_gap)));},"same-byte prior metadata drift admitted");
    // Fresh physical observations are also checked, not just owned steps.
    auto observed=observations(s);observed[0].layout=false_gap;
    reject([&]{static_cast<void>(append(db,s,review_recovery(s,b,102,observed)));},"fresh recovery accepted changed prior metadata");
    s=append(db,s,step(s,0,r::Position::GapRetained,real_gap));
    auto real_after=after(p.paths[0]);auto false_after=real_after;
    false_after.live.object->metadata_hash=j::hex(original.metadata_digest);
    reject([&]{static_cast<void>(append(db,s,step(s,0,r::Position::After,false_after)));},"same-byte after metadata drift admitted");
    false_after=real_after;false_after.retained.object->metadata_hash=j::hex(updated.metadata_digest);
    reject([&]{static_cast<void>(append(db,s,step(s,0,r::Position::After,false_after)));},"untouched retained metadata drift admitted");
    s=append(db,s,step(s,0,r::Position::After,real_after));
    auto wrong_terminal=terminal(s);wrong_terminal.current[0].layout.live.object->metadata_hash=j::hex(original.metadata_digest);
    reject([&]{static_cast<void>(append(db,s,wrong_terminal));},"terminal drifted metadata");
    s=append(db,s,terminal(s));auto first=s.completed.at(p.request);
    check(s.head.generation==1&&s.paths.at("source").version==updated&&s.paths.at("source").live->metadata_hash==j::hex(updated.metadata_digest),
        "metadata-only exact update did not commit");
    std::cout<<"PASS metadata-only update; same-content mismatch denied at prepared/gap/recovery/after/terminal, rollback and legacy codec fail closed\n";

    // Later attempts can be self-consistent physically but must never
    // assign an existing immutable ID to different content, size, metadata.
    std::vector<h::VersionRef> aliases;
    auto metadata_alias=updated;metadata_alias.metadata_digest=original.metadata_digest;aliases.push_back(metadata_alias);
    auto content_alias=updated;content_alias.sha256=hash("different payload");aliases.push_back(content_alias);
    auto length_alias=updated;++length_alias.bytes;aliases.push_back(length_alias);
    for(const auto& changed:aliases){
        auto bad_ref=prepare(s,a,200,201,{path("copy",{},changed,0,j::Disposition::ExplicitCreate,r::Primitive::InstallAbsent,90)});
        auto f=frame(s,bad_ref);bool identity_denied=false;
        try{static_cast<void>(db.append(s.head,f,permit(s,f)));}
        catch(const std::exception& e){identity_denied=std::string_view(e.what())=="immutable version ID rebound to different complete ref";}
        check(identity_denied&&db.replay().head==s.head&&db.replay().immutable_refs==s.immutable_refs,"historical version ID rebound/leaked");
        auto tampered=db.snapshot_reopen();tampered.fixture_inject_frame(f);
        reject([&]{static_cast<void>(tampered.replay());},"rehash-valid historical version alias replayed");
    }
    const auto fresh=version(12,"same fresh content","fresh A");auto fresh_conflict=fresh;fresh_conflict.metadata_digest=updated.metadata_digest;
    auto duplicate_plan=prepare(s,a,202,203,{path("copy-a",{},fresh,0,j::Disposition::ExplicitCreate,r::Primitive::InstallAbsent,91),
        path("copy-b",{},fresh_conflict,0,j::Disposition::ExplicitCreate,r::Primitive::InstallAbsent,92)});
    reject([&]{static_cast<void>(append(db,s,duplicate_plan));},"same plan rebound fresh immutable ID");
    check(!db.replay().immutable_refs.contains(fresh.version),"partially rejected plan leaked first ref");
    // Legitimate exact immutable ref reuse across separate paths/inodes is
    // still possible; it does not share mutable file identity or create grant.
    auto shared=prepare(s,a,204,205,{path("copy",{},updated,0,j::Disposition::ExplicitCreate,r::Primitive::InstallAbsent,93)});
    s=append(db,s,shared);s=finish(db,s);
    check(s.immutable_refs.size()==2&&s.paths.at("copy").version==updated&&
        s.paths.at("copy").live->stamp.id!=s.paths.at("source").live->stamp.id,"valid exact immutable ref sharing lost");
    const auto ref=j::Original{p.request,p.operation,first.terminal_digest};
    auto undo=prepare(s,b,300,301,{path("source",updated,original,1,j::Disposition::Tracked,r::Primitive::SwapReplace,94)},j::Direction::Undo,ref);
    auto wrong_undo=undo;wrong_undo.paths[0].change.after->metadata_digest=updated.metadata_digest;
    wrong_undo.paths[0].physical.after->metadata_hash=j::hex(updated.metadata_digest);
    wrong_undo.paths[0].initial.stage=r::present(*wrong_undo.paths[0].physical.after);wrong_undo.review_digest=j::review_digest(wrong_undo);
    reject([&]{static_cast<void>(append(db,s,wrong_undo));},"undo rebound original metadata ref");
    s=append(db,s,undo);s=finish(db,s);check(s.paths.at("source").version==original&&s.completed.at(p.request).undone,"exact metadata undo");
    auto redo=prepare(s,a,302,303,{path("source",original,updated,3,j::Disposition::Tracked,r::Primitive::SwapReplace,95)},j::Direction::Redo,ref);
    s=append(db,s,redo);s=finish(db,s);check(s.paths.at("source").version==updated&&!s.completed.at(p.request).undone,"exact metadata redo");
    auto away=prepare(s,a,304,305,{path("source",updated,original,4,j::Disposition::Tracked,r::Primitive::SwapReplace,96)});
    s=append(db,s,away);s=finish(db,s);
    auto back=prepare(s,a,306,307,{path("source",original,updated,5,j::Disposition::Tracked,r::Primitive::SwapReplace,97)});
    s=append(db,s,back);s=finish(db,s);
    auto aba=prepare(s,b,308,309,{path("source",updated,original,6,j::Disposition::Tracked,r::Primitive::SwapReplace,98)},j::Direction::Undo,ref);
    reject([&]{static_cast<void>(append(db,s,aba));},"metadata same-ref ABA accepted");
    auto reopened=db.snapshot_reopen().replay();
    check(reopened.head==s.head&&reopened.immutable_refs==s.immutable_refs&&reopened.immutable_refs.size()==2&&reopened.paths==s.paths&&
        reopened.completed.at(p.request).plan==p&&reopened.completed.at(p.request).terminal_digest==first.terminal_digest&&
        reopened.paths.at("copy").version==updated,"registry or original actor/ref lost on replay");
    std::cout<<"PASS immutable version ID whole-ref binding in same plan/history/replay; exact reuse, metadata Undo/Redo and same-ref ABA fence\n";
}
}
int main(){try{
    std::cout<<"SQLite runtime "<<sqlite3_libversion()<<"; isolated portable candidate, in-memory only\n";
    reviewed_forward_recovery_undo_redo();held_and_tamper();receipt_capacity();exact_metadata_and_immutable_refs();return 0;
}catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}}
