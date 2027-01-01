#pragma once
// Portable, isolated retention-step journal *candidate*. It is deliberately
// not the existing Engine writer, an OS operation, MXC or a permission
// mechanism. Synthetic host facts in tests must never be used in production.
#include "wte_retention_layout.hpp"
#include "wte_host_adapter.hpp"
#include "wte_sha256.hpp"
#include <bit>
#include <map>
#include <set>
#include <limits>
#include <variant>
#include <algorithm>
namespace wte::retention::journal {
using host::Binding;using host::Id;using host::Digest;using host::VersionRef;using host::Change;
inline void require(bool value,const char* reason){if(!value)throw std::runtime_error(reason);}
constexpr U64 MAX_PATHS=16,MAX_FRAMES=512,MAX_FRAME_BYTES=128*1024,MAX_LOG_BYTES=4*1024*1024;
// A bounded experiment cannot reserve infinitely many fresh admissions.
// Once exhausted, retain the same pending operation for explicit inspection;
// no old grant can be replayed and no terminal/held space can be borrowed.
constexpr U64 MAX_RECOVERY_REVIEWS=2;
const inline std::string ZERO_HASH(64,'0');

// Modes merely distinguish an exact reviewed protected delta from an
// untracked ordinary result. Never infer this from a filename or directory.
enum class Disposition:U64{Tracked=1,ReviewedExisting=2,ExplicitCreate=3,OrdinaryOutput=4};
enum class Direction:U64{Forward=1,Undo=2,Redo=3};
enum class StepKind:U64{OwnedObservation=1,RecoveredObservation=2};
struct SlotBinding{Identity parent;Id slot;bool operator==(const SlotBinding&)const=default;};
struct PathPlan{
    Change change;Disposition disposition;Plan physical;
    SlotBinding live,stage,retained;
    Layout initial;std::string sync_digest;
    bool operator==(const PathPlan&)const=default;
};
struct Initial{std::string relative;VersionRef version;Object live;bool operator==(const Initial&)const=default;};
struct Genesis{Binding owner;Identity root;std::vector<Initial> protected_heads;bool operator==(const Genesis&)const=default;};
struct Original{Id request;U64 operation{};std::string terminal_digest;bool operator==(const Original&)const=default;};
struct Prepared{
    Binding origin;Id request,review;U64 operation{},base_generation{};Direction direction;
    std::optional<Original> reverses;std::vector<PathPlan> paths;std::string reviewed_prefix,review_digest;
    bool operator==(const Prepared&)const=default;
};
struct Observation{U64 last_step{};Layout layout;bool operator==(const Observation&)const=default;};
struct Recovery{
    Binding actor;Id request,review;U64 operation{};std::string plan_digest;
    std::vector<Observation> current;std::string reviewed_prefix,review_digest;
    bool operator==(const Recovery&)const=default;
};
struct Step{
    Binding actor;Id request,review;U64 operation{},path_index{},prior_step{};
    std::string plan_digest;StepKind kind;Position phase;Layout observed;std::string sync_digest;
    bool operator==(const Step&)const=default;
};
struct Held{
    Binding actor;Id request,review;U64 operation{},path_index{},prior_step{};
    std::string plan_digest;Position reason;Layout observed;
    bool operator==(const Held&)const=default;
};
struct Terminal{
    Binding actor;Id request,review;U64 operation{};std::string plan_digest;
    std::vector<Observation> current;std::string sync_digest;bool operator==(const Terminal&)const=default;
};
using Body=std::variant<Genesis,Prepared,Recovery,Step,Held,Terminal>;
struct Head{U64 sequence{},generation{},pending{},last_operation{};std::string prefix=ZERO_HASH;bool operator==(const Head&)const=default;};
struct Frame{U64 sequence{};std::string previous;Body body;};
struct PathHead{std::optional<VersionRef> version;U64 revision{};std::optional<Object> live;bool operator==(const PathHead&)const=default;};
struct Completed {
    Prepared plan;std::string terminal_digest;Binding terminal_actor;U64 committed_generation{},last_effect_generation{};bool undone{};
};
struct PendingPath{DurableStep last;U64 sequence{};};
struct Attempt{Binding actor;Id review;std::string digest;};
struct Pending {
    Prepared plan;std::vector<PendingPath> paths;Attempt recorded;
    std::optional<std::vector<Observation>> recovery_observed;
    std::set<Id> review_ids;std::optional<Held> held;
};
struct State {
    Head head;std::optional<Genesis> genesis;std::map<std::string,PathHead> paths;
    std::map<Id,Completed> completed;std::optional<Pending> pending;
    U64 logical_bytes{};
    // Derived solely by canonical replay, not a second journal or version
    // store. Same immutable ID may be shared only with its full exact ref.
    // Includes Genesis and all durably reviewed Prepared before/after refs,
    // including held/pending operations; terminal/undo/redo never remove it.
    std::map<Id,VersionRef> immutable_refs;
};

// Canonical bounded fixture bytes. No JSON coercion, paths outside existing
// relative locator shape, unknown enums, partial record or trailing bytes.
struct Encoder{
    std::string bytes;
    void word(U64 v){for(unsigned i=0;i<8;++i)bytes.push_back(static_cast<char>((v>>(8*i))&255));}
    void str(std::string_view v){require(v.size()<=MAX_FRAME_BYTES,"retention string bound");word(v.size());bytes.append(v);}
    template<std::size_t N>void arr(const std::array<std::uint8_t,N>& v){for(auto b:v)bytes.push_back(static_cast<char>(b));}
    void flag(bool v){word(v?1:0);}
};
struct Decoder{
    std::string_view bytes;std::size_t at=0;
    U64 word(){require(bytes.size()-at>=8,"truncated retention word");U64 v=0;for(unsigned i=0;i<8;++i)v|=static_cast<U64>(static_cast<unsigned char>(bytes[at++]))<<(8*i);return v;}
    std::string str(U64 maximum=MAX_FRAME_BYTES){auto n=word();require(n<=maximum&&n<=bytes.size()-at,"truncated/bounded retention string");auto v=std::string(bytes.substr(at,static_cast<std::size_t>(n)));at+=static_cast<std::size_t>(n);return v;}
    template<std::size_t N>std::array<std::uint8_t,N> arr(){require(bytes.size()-at>=N,"truncated retention id/digest");std::array<std::uint8_t,N> v{};for(auto& b:v)b=static_cast<std::uint8_t>(bytes[at++]);return v;}
    bool flag(){auto v=word();require(v<=1,"noncanonical flag");return v!=0;}
    U64 count(){auto n=word();require(n<=MAX_PATHS,"retention path count bound");return n;}
    void end(){require(at==bytes.size(),"trailing retention bytes");}
};
template<class T,class F>inline void opt_put(Encoder& e,const std::optional<T>& o,F put){e.flag(o.has_value());if(o)put(e,*o);}
template<class T,class F>inline std::optional<T> opt_get(Decoder& d,F get){if(!d.flag())return {};return get(d);}
inline void put(Encoder& e,const Binding& b){
    e.word(static_cast<U64>(b.subject));e.arr(b.workspace);e.arr(b.subject_id);e.arr(b.actor);e.arr(b.session);e.arr(b.lease);
    opt_put(e,b.task,[](Encoder& w,const Id& v){w.arr(v);});e.word(b.project_revision);e.word(b.policy_revision);e.word(b.writer_epoch);
}
inline Binding binding(Decoder& d){
    Binding b{};b.subject=static_cast<host::Subject>(d.word());b.workspace=d.arr<16>();b.subject_id=d.arr<16>();b.actor=d.arr<16>();b.session=d.arr<16>();b.lease=d.arr<16>();
    b.task=opt_get<Id>(d,[](Decoder& x){return x.arr<16>();});b.project_revision=d.word();b.policy_revision=d.word();b.writer_epoch=d.word();return b;
}
inline void put(Encoder& e,const Identity& id){e.word(static_cast<U64>(id.host));for(auto v:id.volume)e.word(v);for(auto v:id.object)e.word(v);}
inline Identity identity(Decoder& d){Identity id{};id.host=static_cast<Host>(d.word());for(auto& v:id.volume)v=d.word();for(auto& v:id.object)v=d.word();return id;}
inline void put(Encoder& e,const FileStamp& s){
    put(e,s.id);e.word(s.bytes);e.word(s.mode_or_attributes);
    for(auto v:s.modified)e.word(std::bit_cast<U64>(v));
    for(auto v:s.changed)e.word(std::bit_cast<U64>(v));
}
inline FileStamp stamp(Decoder& d){
    FileStamp s{};s.id=identity(d);s.bytes=d.word();s.mode_or_attributes=d.word();
    for(auto& v:s.modified)v=std::bit_cast<std::int64_t>(d.word());
    for(auto& v:s.changed)v=std::bit_cast<std::int64_t>(d.word());
    return s;
}
inline void put(Encoder& e,const Object& o){put(e,o.stamp);e.str(o.hash);e.str(o.metadata_hash);}
inline Object object(Decoder& d){return {stamp(d),d.str(64),d.str(64)};}
inline void put(Encoder& e,const Slot& s){e.word(static_cast<U64>(s.kind));opt_put(e,s.object,[](Encoder& w,const Object& x){put(w,x);});}
inline Slot slot(Decoder& d){return {static_cast<Kind>(d.word()),opt_get<Object>(d,object)};}
inline void put(Encoder& e,const Layout& l){put(e,l.live);put(e,l.stage);put(e,l.retained);}
inline Layout layout(Decoder& d){return {slot(d),slot(d),slot(d)};}
inline void put(Encoder& e,const Plan& p){e.word(static_cast<U64>(p.method));opt_put(e,p.before,[](Encoder& w,const Object& x){put(w,x);});opt_put(e,p.after,[](Encoder& w,const Object& x){put(w,x);});}
inline Plan plan(Decoder& d){return {static_cast<Primitive>(d.word()),opt_get<Object>(d,object),opt_get<Object>(d,object)};}
inline void put(Encoder& e,const VersionRef& v){e.arr(v.version);e.arr(v.sha256);e.arr(v.metadata_digest);e.word(v.bytes);}
inline VersionRef version(Decoder& d){return {d.arr<16>(),d.arr<32>(),d.arr<32>(),d.word()};}
inline void put(Encoder& e,const Change& c){
    e.str(c.relative_path);opt_put(e,c.before,[](Encoder& w,const VersionRef& v){put(w,v);});opt_put(e,c.after,[](Encoder& w,const VersionRef& v){put(w,v);});
    e.word(c.before_revision);e.word(static_cast<U64>(c.scope));
}
inline Change change(Decoder& d){return {d.str(4096),opt_get<VersionRef>(d,version),opt_get<VersionRef>(d,version),d.word(),static_cast<host::FileClass>(d.word())};}
inline void put(Encoder& e,const SlotBinding& b){put(e,b.parent);e.arr(b.slot);}
inline SlotBinding slot_binding(Decoder& d){return {identity(d),d.arr<16>()};}
inline void put(Encoder& e,const PathPlan& p){put(e,p.change);e.word(static_cast<U64>(p.disposition));put(e,p.physical);put(e,p.live);put(e,p.stage);put(e,p.retained);put(e,p.initial);e.str(p.sync_digest);}
inline PathPlan path_plan(Decoder& d){return {change(d),static_cast<Disposition>(d.word()),plan(d),slot_binding(d),slot_binding(d),slot_binding(d),layout(d),d.str(64)};}
inline void put(Encoder& e,const Original& o){e.arr(o.request);e.word(o.operation);e.str(o.terminal_digest);}
inline Original original(Decoder& d){return {d.arr<16>(),d.word(),d.str(64)};}
inline void put(Encoder& e,const Observation& o){e.word(o.last_step);put(e,o.layout);}
inline Observation observation(Decoder& d){return {d.word(),layout(d)};}
template<class T,class F>inline void vector_put(Encoder& e,const std::vector<T>& v,F fn){require(v.size()<=MAX_PATHS,"retention vector bound");e.word(v.size());for(const auto& item:v)fn(e,item);}
template<class T,class F>inline std::vector<T> vector_get(Decoder& d,F fn){std::vector<T> out;const auto size=d.count();out.reserve(static_cast<std::size_t>(size));for(U64 i=0;i<size;++i)out.push_back(fn(d));return out;}
inline void put(Encoder& e,const Genesis& g){put(e,g.owner);put(e,g.root);vector_put(e,g.protected_heads,[](Encoder& w,const Initial& x){w.str(x.relative);put(w,x.version);put(w,x.live);});}
inline Genesis genesis(Decoder& d){return {binding(d),identity(d),vector_get<Initial>(d,[](Decoder& x){return Initial{x.str(4096),version(x),object(x)};})};}
inline void put(Encoder& e,const Prepared& p){
    put(e,p.origin);e.arr(p.request);e.arr(p.review);e.word(p.operation);e.word(p.base_generation);e.word(static_cast<U64>(p.direction));
    opt_put(e,p.reverses,[](Encoder& w,const Original& o){put(w,o);});vector_put(e,p.paths,[](Encoder& w,const PathPlan& v){put(w,v);});e.str(p.reviewed_prefix);e.str(p.review_digest);
}
inline Prepared prepared(Decoder& d){
    Prepared p{};p.origin=binding(d);p.request=d.arr<16>();p.review=d.arr<16>();p.operation=d.word();p.base_generation=d.word();p.direction=static_cast<Direction>(d.word());
    p.reverses=opt_get<Original>(d,original);p.paths=vector_get<PathPlan>(d,path_plan);p.reviewed_prefix=d.str(64);p.review_digest=d.str(64);return p;
}
inline void put(Encoder& e,const Recovery& r){
    put(e,r.actor);e.arr(r.request);e.arr(r.review);e.word(r.operation);e.str(r.plan_digest);vector_put(e,r.current,[](Encoder& w,const Observation& o){put(w,o);});e.str(r.reviewed_prefix);e.str(r.review_digest);
}
inline Recovery recovery(Decoder& d){return {binding(d),d.arr<16>(),d.arr<16>(),d.word(),d.str(64),vector_get<Observation>(d,observation),d.str(64),d.str(64)};}
inline void put(Encoder& e,const Step& s){put(e,s.actor);e.arr(s.request);e.arr(s.review);e.word(s.operation);e.word(s.path_index);e.word(s.prior_step);e.str(s.plan_digest);e.word(static_cast<U64>(s.kind));e.word(static_cast<U64>(s.phase));put(e,s.observed);e.str(s.sync_digest);}
inline Step step(Decoder& d){return {binding(d),d.arr<16>(),d.arr<16>(),d.word(),d.word(),d.word(),d.str(64),static_cast<StepKind>(d.word()),static_cast<Position>(d.word()),layout(d),d.str(64)};}
inline void put(Encoder& e,const Held& h){put(e,h.actor);e.arr(h.request);e.arr(h.review);e.word(h.operation);e.word(h.path_index);e.word(h.prior_step);e.str(h.plan_digest);e.word(static_cast<U64>(h.reason));put(e,h.observed);}
inline Held held(Decoder& d){return {binding(d),d.arr<16>(),d.arr<16>(),d.word(),d.word(),d.word(),d.str(64),static_cast<Position>(d.word()),layout(d)};}
inline void put(Encoder& e,const Terminal& t){put(e,t.actor);e.arr(t.request);e.arr(t.review);e.word(t.operation);e.str(t.plan_digest);vector_put(e,t.current,[](Encoder& w,const Observation& o){put(w,o);});e.str(t.sync_digest);}
inline Terminal terminal(Decoder& d){return {binding(d),d.arr<16>(),d.arr<16>(),d.word(),d.str(64),vector_get<Observation>(d,observation),d.str(64)};}
inline std::string encode(const Frame& f){
    Encoder e;e.str("WTE-RETENTION-CANDIDATE");e.word(2);e.word(f.sequence);e.str(f.previous);e.word(f.body.index()+1);
    std::visit([&](const auto& b){put(e,b);},f.body);require(e.bytes.size()<=MAX_FRAME_BYTES,"retention frame bound");return e.bytes;
}
inline Frame decode(std::string_view bytes){
    require(bytes.size()<=MAX_FRAME_BYTES,"retention frame bound");Decoder d{bytes};
    require(d.str(32)=="WTE-RETENTION-CANDIDATE"&&d.word()==2,"unknown retention wire version");
    Frame f{d.word(),d.str(64),Genesis{}};switch(d.word()){
        case 1:f.body=genesis(d);break;case 2:f.body=prepared(d);break;case 3:f.body=recovery(d);break;
        case 4:f.body=step(d);break;case 5:f.body=held(d);break;case 6:f.body=terminal(d);break;
        default:throw std::runtime_error("unknown retention frame");
    }
    d.end();require(encode(f)==bytes,"noncanonical retention frame");return f;
}
inline std::string review_digest(Prepared p){p.review_digest.clear();Encoder e;e.str("retention-prepared-review-v2");put(e,p);return proof::sha256_bytes(e.bytes);}
inline std::string review_digest(Recovery r){r.review_digest.clear();Encoder e;e.str("retention-recovery-review-v2");put(e,r);return proof::sha256_bytes(e.bytes);}
inline std::string hex(const Digest& v){constexpr char digits[]="0123456789abcdef";std::string s;s.reserve(64);for(auto b:v){s.push_back(digits[b>>4]);s.push_back(digits[b&15]);}return s;}
inline bool nonzero_digest(const Digest& d){return std::any_of(d.begin(),d.end(),[](auto b){return b!=0;});}
inline bool good_identity(const Identity& id){return (id.host==Host::Linux||id.host==Host::Windows||id.host==Host::Darwin)&&id.object!=std::array<U64,2>{}&&id.volume!=std::array<U64,2>{};}
inline bool good_version(const VersionRef& v){return host::valid(v.version)&&nonzero_digest(v.sha256)&&nonzero_digest(v.metadata_digest);}
inline bool object_matches(const std::optional<Object>& o,const std::optional<VersionRef>& v){
    return o.has_value()==v.has_value()&&(!o||(valid(*o)&&good_identity(o->stamp.id)&&good_version(*v)&&
        o->stamp.bytes==v->bytes&&o->hash==hex(v->sha256)&&o->metadata_hash==hex(v->metadata_digest)));
}
inline void remember_ref(State& s,const VersionRef& v){
    require(good_version(v),"invalid immutable version ref");
    const auto [it,inserted]=s.immutable_refs.emplace(v.version,v);
    require(inserted||it->second==v,"immutable version ID rebound to different complete ref");
}
inline bool good_slot(const Slot& s){
    if(s.kind==Kind::Absent||s.kind==Kind::Unproved)return !s.object;
    return s.kind==Kind::Ordinary&&s.object&&valid(*s.object)&&good_identity(s.object->stamp.id);
}
inline bool good_layout(const Layout& l){return good_slot(l.live)&&good_slot(l.stage)&&good_slot(l.retained);}
inline bool same_scope(const Binding& a,const Binding& b){return host::same_subject(a,b);}
inline void verify_scope(const State& s,const Binding& b){require(s.genesis&&host::valid(b)&&same_scope(s.genesis->owner,b),"foreign retention owner");}
inline const Pending& at_pending(const State& s,const Id& request,U64 op,std::string_view digest){
    require(s.pending&&s.head.pending==op&&s.pending->plan.operation==op&&s.pending->plan.request==request&&s.pending->plan.review_digest==digest,
        "foreign pending retention identity");return *s.pending;
}
inline Pending& at_pending(State& s,const Id& request,U64 op,std::string_view digest){
    static_cast<void>(at_pending(static_cast<const State&>(s),request,op,digest));return *s.pending;
}
inline void verify_attempt(const Pending& p,const Binding& actor,const Id& review){
    require(!p.held&&p.recorded.actor==actor&&p.recorded.review==review,"stale, foreign or held attempt");
}
inline void validate_plan(const State& s,const Prepared& p){
    verify_scope(s,p.origin);require(!s.pending&&s.head.pending==0&&s.head.last_operation<std::numeric_limits<U64>::max()&&
        p.operation==s.head.last_operation+1&&p.base_generation==s.head.generation&&host::valid(p.request)&&host::valid(p.review)&&
        !s.completed.contains(p.request)&&!p.paths.empty()&&p.paths.size()<=MAX_PATHS&&p.reviewed_prefix==s.head.prefix&&hash_shape(p.review_digest)&&p.review_digest==review_digest(p),
        "invalid prepared retention plan or reused request");
    const Completed* prior=nullptr;
    if(p.direction==Direction::Forward)require(!p.reverses,"forward carries reversal");
    else{
        require((p.direction==Direction::Undo||p.direction==Direction::Redo)&&p.reverses&&p.reverses->request!=p.request,"invalid reversal direction");
        auto found=s.completed.find(p.reverses->request);
        require(found!=s.completed.end()&&found->second.plan.direction==Direction::Forward&&found->second.plan.operation==p.reverses->operation&&
            found->second.terminal_digest==p.reverses->terminal_digest&&(p.direction==Direction::Undo?!found->second.undone:found->second.undone)&&
            found->second.plan.paths.size()==p.paths.size(),"stale or foreign reversal origin");
        prior=&found->second;
    }
    std::string previous;std::set<Id> slots;std::vector<Identity> objects;
    for(std::size_t i=0;i<p.paths.size();++i){
        const auto& x=p.paths[i];const auto& c=x.change;require(host::relative_shape(c.relative_path)&&(previous.empty()||previous<c.relative_path)&&
            c.scope==host::FileClass::Protected&&c.before!=c.after&&c.before_revision<=p.base_generation&&
            (!c.before||good_version(*c.before))&&(!c.after||good_version(*c.after))&&
            (!c.before||!c.after||c.before->version!=c.after->version)&&valid(x.physical)&&
            object_matches(x.physical.before,c.before)&&object_matches(x.physical.after,c.after)&&good_layout(x.initial)&&
            classify(x.physical,x.initial)==Position::Before&&hash_shape(x.sync_digest),"retention path/effect proof unavailable");
        previous=c.relative_path;
        for(const auto* address:{&x.live,&x.stage,&x.retained})
            require(good_identity(address->parent)&&address->parent.same_volume(s.genesis->root)&&host::valid(address->slot)&&slots.insert(address->slot).second,
                "retention slots not independent/bound");
        for(const auto* o:{&x.physical.before,&x.physical.after})if(*o){
            const auto& id=(*o)->stamp.id;require(id.same_volume(s.genesis->root)&&std::find(objects.begin(),objects.end(),id)==objects.end(),"retention object alias or cross volume");objects.push_back(id);
        }
        // An existing tracked live file on another path cannot alias a
        // reviewed prior or independent staged object in this plan.
        for(const auto& [name,head]:s.paths)if(head.live){
            if(x.physical.before&&name!=c.relative_path)require(head.live->stamp.id!=x.physical.before->stamp.id,"before aliases another protected path");
            if(x.physical.after)require(head.live->stamp.id!=x.physical.after->stamp.id,"staged object aliases protected live data");
        }
        auto found=s.paths.find(c.relative_path);
        switch(x.disposition){
            case Disposition::Tracked:
                require(found!=s.paths.end()&&found->second.version==c.before&&found->second.revision==c.before_revision&&found->second.live==x.physical.before,"stale tracked source identity or revision");break;
            case Disposition::ReviewedExisting:
                require(!prior&&found==s.paths.end()&&c.before&&c.before_revision==0,"existing source needs explicit before-image review");break;
            case Disposition::ExplicitCreate:
                require(!prior&&found==s.paths.end()&&!c.before&&c.after&&c.before_revision==0,"explicit create target not absent");break;
            default:throw std::runtime_error("ordinary generated output is outside retention journal");
        }
        if(prior){
            const auto& old=prior->plan.paths[i].change;const bool undo=p.direction==Direction::Undo;
            require(x.disposition==Disposition::Tracked&&c.relative_path==old.relative_path&&c.before==(undo?old.after:old.before)&&c.after==(undo?old.before:old.after)&&
                c.before_revision==prior->last_effect_generation,"reversal must use original immutable refs and exact path revision (no ABA)");
        }
    }
}

// Conservative encoded receipt bounds, derived from the actual v2 encoder:
// fixed-width numbers/IDs, a present optional task, every layout slot
// present and every digest exactly 64 hex characters. No raw path or
// variable-length fields occur in Step/Held/Recovery/Terminal. Synthetic
// objects here are byte-count inputs only, never authority or observations.
struct ReceiptSizes {U64 step{},held{},recovery{},terminal{};};
inline const ReceiptSizes& receipt_sizes(std::size_t paths){
    require(paths>0&&paths<=MAX_PATHS,"invalid receipt path bound");
    static const auto sizes=[]{
        std::array<ReceiptSizes,MAX_PATHS+1> result{};
        const std::string digest(64,'f');Binding actor{};actor.task=Id{};
        const auto slot=present(Object{FileStamp{},digest,digest});const Layout full{slot,slot,slot};
        auto count=[&](Body body){return static_cast<U64>(encode(Frame{0,digest,std::move(body)}).size());};
        const auto step=count(Step{actor,{},{},0,0,0,digest,StepKind::OwnedObservation,Position::After,full,digest});
        const auto held=count(Held{actor,{},{},0,0,0,digest,Position::Uncertain,full});
        for(std::size_t n=1;n<result.size();++n){
            std::vector<Observation> all(n,Observation{0,full});
            result[n]={step,held,count(Recovery{actor,{},{},0,digest,all,digest,digest}),
                count(Terminal{actor,{},{},0,digest,all,digest})};
        }
        return result;
    }();
    return sizes[paths];
}
struct ReceiptReserve {U64 frames{},bytes{};bool operator==(const ReceiptReserve&)const=default;};
inline ReceiptReserve remaining_receipts(const State& s){
    if(!s.pending||s.pending->held)return {};
    const auto& p=*s.pending;
    require(p.paths.size()==p.plan.paths.size()&&!p.review_ids.empty()&&p.review_ids.size()<=1+MAX_RECOVERY_REVIEWS,
        "invalid pending receipt budget");
    const auto& sizes=receipt_sizes(p.paths.size());U64 steps=0;
    for(std::size_t i=0;i<p.paths.size();++i){
        switch(p.paths[i].last.phase){
            case Position::Before:steps+=p.plan.paths[i].physical.method==Primitive::RetainThenInstall?2:1;break;
            case Position::GapRetained:++steps;break;
            case Position::After:break;
            default:throw std::runtime_error("invalid durable phase for receipt budget");
        }
    }
    const U64 fresh=MAX_RECOVERY_REVIEWS-(static_cast<U64>(p.review_ids.size())-1);
    // Upper bound <= (2*MAX_PATHS + MAX_RECOVERY_REVIEWS + 2)*MAX_FRAME_BYTES
    // fits U64. Reserve both terminal AND held (although mutually exclusive);
    // no receipt is forced to consume space promised to later steps.
    return {steps+fresh+2,steps*sizes.step+fresh*sizes.recovery+sizes.terminal+sizes.held};
}
struct CapacityLimits {U64 frames=MAX_FRAMES,bytes=MAX_LOG_BYTES;};
// Reducer uses canonical v2 maxima. The isolated SQLite fixture may apply
// smaller limits using this exact predicate to exercise both boundaries;
// no caller may enlarge the real bounds and no limits are persisted as a grant.
inline bool capacity_fits(const State& s,CapacityLimits limit={}){
    if(limit.frames>MAX_FRAMES||limit.bytes>MAX_LOG_BYTES||s.head.sequence>limit.frames||s.logical_bytes>limit.bytes)
        return false;
    const auto reserve=remaining_receipts(s);
    return reserve.frames<=limit.frames-s.head.sequence&&reserve.bytes<=limit.bytes-s.logical_bytes;
}
inline void reduce_draft(State& s,const Frame& f){
    auto raw=encode(f);require(s.head.sequence<MAX_FRAMES&&f.sequence==s.head.sequence+1&&f.sequence<=MAX_FRAMES&&f.previous==s.head.prefix&&
        s.logical_bytes<=MAX_LOG_BYTES&&raw.size()<=MAX_LOG_BYTES-s.logical_bytes,"retention stale prefix/sequence or log bound");
    auto digest=proof::sha256_bytes(raw);
    if(auto* g=std::get_if<Genesis>(&f.body)){
        require(!s.genesis&&f.sequence==1&&host::valid(g->owner)&&good_identity(g->root),"invalid retention genesis");
        std::string previous;std::vector<Identity> identities;
        for(const auto& x:g->protected_heads){require(host::relative_shape(x.relative)&&(previous.empty()||previous<x.relative)&&good_version(x.version)&&
                object_matches(x.live,x.version)&&x.live.stamp.id.same_volume(g->root)&&std::find(identities.begin(),identities.end(),x.live.stamp.id)==identities.end(),"invalid or aliased protected baseline");
            previous=x.relative;identities.push_back(x.live.stamp.id);remember_ref(s,x.version);
            s.paths.emplace(x.relative,PathHead{x.version,0,x.live});}
        s.genesis=*g;
    }else if(auto* p=std::get_if<Prepared>(&f.body)){
        validate_plan(s,*p);
        // Check every full immutable ref, including repeated IDs within the
        // same plan, prior history and concurrent path reuse. No map entry
        // can escape a rejected reducer draft or failed SQLite commit.
        for(const auto& path:p->paths){
            if(path.change.before)remember_ref(s,*path.change.before);
            if(path.change.after)remember_ref(s,*path.change.after);
        }
        Pending q{*p,{},Attempt{p->origin,p->review,p->review_digest},{},{p->review},{}};
        for(const auto& path:p->paths)q.paths.push_back({DurableStep{Position::Before,path.initial,true},f.sequence});
        s.head.last_operation=p->operation;s.head.pending=p->operation;s.pending=std::move(q);
    }else if(auto* r=std::get_if<Recovery>(&f.body)){
        auto& p=at_pending(s,r->request,r->operation,r->plan_digest);verify_scope(s,r->actor);
        require(p.review_ids.size()<=MAX_RECOVERY_REVIEWS,"finite fresh recovery receipt budget exhausted; retain pending");
        require(!p.held&&r->actor.writer_epoch>p.recorded.actor.writer_epoch&&host::valid(r->review)&&!p.review_ids.contains(r->review)&&
            r->current.size()==p.paths.size()&&r->reviewed_prefix==s.head.prefix&&hash_shape(r->review_digest)&&r->review_digest==review_digest(*r),"invalid fresh recovery review");
        for(std::size_t i=0;i<p.paths.size();++i){
            const auto& last=p.paths[i];const auto& current=r->current[i];const auto& plan=p.plan.paths[i].physical;
            require(current.last_step==last.sequence&&good_layout(current.layout),"stale recovery step");
            // An earlier durable recovery review already observed an
            // unacknowledged move. A newer owner cannot forget it and
            // replay the syscall at the old phase or mutate its stamp.
            if(p.recovery_observed&&p.recovery_observed->at(i).layout!=last.last.exact_layout)
                require(current.layout==p.recovery_observed->at(i).layout,"prior recovery observation drifted; retain and freeze");
            require(current.layout==last.last.exact_layout||immediate_observation(plan,last.last,current.layout),"recovery observed unexpected/jumped phase; hold, no automatic repair");
        }
        p.recorded={r->actor,r->review,r->review_digest};p.review_ids.insert(r->review);p.recovery_observed=r->current;
    }else if(auto* t=std::get_if<Step>(&f.body)){
        auto& p=at_pending(s,t->request,t->operation,t->plan_digest);verify_attempt(p,t->actor,t->review);
        require(t->path_index<p.paths.size()&&hash_shape(t->sync_digest)&&good_layout(t->observed),"invalid step proof");
        auto& last=p.paths.at(static_cast<std::size_t>(t->path_index));const auto& plan=p.plan.paths.at(static_cast<std::size_t>(t->path_index)).physical;
        require(last.sequence==t->prior_step&&immediate_observation(plan,last.last,t->observed)&&classify(plan,t->observed)==t->phase&&
            (t->phase==Position::GapRetained||t->phase==Position::After),"step skipped, repeated or invalid");
        const bool recovered=p.recovery_observed&&p.recovery_observed->at(static_cast<std::size_t>(t->path_index)).layout!=last.last.exact_layout;
        if(recovered)require(t->kind==StepKind::RecoveredObservation&&p.recovery_observed->at(static_cast<std::size_t>(t->path_index)).layout==t->observed,
            "fresh recovery permits recording only exact already-observed step, not re-execution");
        else require(t->kind==StepKind::OwnedObservation,"no exact fresh recovery observation");
        last={DurableStep{t->phase,t->observed,true},f.sequence};
        if(p.recovery_observed)p.recovery_observed->at(static_cast<std::size_t>(t->path_index))=Observation{f.sequence,t->observed};
    }else if(auto* h=std::get_if<Held>(&f.body)){
        auto& p=at_pending(s,h->request,h->operation,h->plan_digest);verify_attempt(p,h->actor,h->review);
        require(h->path_index<p.paths.size()&&good_layout(h->observed)&&p.paths.at(static_cast<std::size_t>(h->path_index)).sequence==h->prior_step&&
            (h->reason==Position::NameConflict||h->reason==Position::ConflictHeld||h->reason==Position::Uncertain)&&
            classify(p.plan.paths.at(static_cast<std::size_t>(h->path_index)).physical,h->observed)==h->reason,"unknown held receipt");
        p.held=*h; // keep original pending + exact evidence; no retry/cleanup/publication
    }else if(auto* t=std::get_if<Terminal>(&f.body)){
        auto& p=at_pending(s,t->request,t->operation,t->plan_digest);verify_attempt(p,t->actor,t->review);
        require(t->current.size()==p.paths.size()&&hash_shape(t->sync_digest)&&s.head.generation<std::numeric_limits<U64>::max(),"terminal scope or generation unavailable");
        for(std::size_t i=0;i<p.paths.size();++i){
            const auto& last=p.paths[i];const auto& current=t->current[i];
            require(last.last.phase==Position::After&&current.last_step==last.sequence&&good_layout(current.layout)&&current.layout==last.last.exact_layout&&
                classify(p.plan.paths[i].physical,current.layout)==Position::After,"all exact durable after steps required before terminal");
        }
        const auto generation=s.head.generation+1;
        for(std::size_t i=0;i<p.plan.paths.size();++i){const auto& x=p.plan.paths[i];const auto& live=t->current[i].layout.live;
            require(object_matches(live.object,x.change.after),"terminal logical version/live witness differs");
            s.paths.insert_or_assign(x.change.relative_path,PathHead{x.change.after,generation,live.object});
        }
        if(p.plan.reverses){auto& original=s.completed.at(p.plan.reverses->request);original.undone=p.plan.direction==Direction::Undo;original.last_effect_generation=generation;}
        require(s.completed.emplace(p.plan.request,Completed{p.plan,digest,t->actor,generation,generation,false}).second,"duplicate terminal");
        s.head.generation=generation;s.head.pending=0;s.pending.reset();
    }else throw std::runtime_error("unknown retention frame");
    s.logical_bytes+=raw.size();s.head.sequence=f.sequence;s.head.prefix=std::move(digest);
    // Applies to canonical append AND replay before the draft can escape.
    // Held/terminal close the reserve; every other pending transition
    // must retain enough room for the rest of the reviewed operation.
    require(capacity_fits(s),"retention receipt capacity exhausted; refuse new effect/approval");
}
// Publish only a completely validated draft; invalid partial replay never
// mutates the caller's authoritative candidate state.
inline State advance(const State& current,const Frame& f){State next=current;reduce_draft(next,f);return next;}
// Candidate fixture's explicit CURRENT owner facts. They are not a model
// flag or a persisted grant; production must supply actual namespace and
// life/lease proofs. Replayed State only has an audit Attempt, never this.
struct FixturePermit{Binding actor;Id request,review;std::string review_digest;Head expected;bool current_guard,namespace_proved;};
inline void validate_fixture_permit(const State& s,const Frame& frame,const FixturePermit& a){
    require(a.current_guard&&a.namespace_proved&&a.expected==s.head,"fixture owner/CAS evidence missing");
    auto check=[&](const Binding& actor,const Id& request,const Id& review,const std::string& digest){
        require(a.actor==actor&&a.request==request&&a.review==review&&a.review_digest==digest,"fixture owner review differs");
    };
    if(auto* p=std::get_if<Prepared>(&frame.body))check(p->origin,p->request,p->review,p->review_digest);
    else if(auto* r=std::get_if<Recovery>(&frame.body))check(r->actor,r->request,r->review,r->review_digest);
    else if(!std::holds_alternative<Genesis>(frame.body)){
        require(s.pending.has_value(),"fixture pending authority unavailable");check(s.pending->recorded.actor,s.pending->plan.request,s.pending->recorded.review,s.pending->recorded.digest);
    }else throw std::runtime_error("genesis uses isolated fixture setup only");
}
} // namespace wte::retention::journal
