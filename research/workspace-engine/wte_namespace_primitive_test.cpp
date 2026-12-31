// Linux kernel primitive proof ONLY. No Engine/authority integration, no
// caller-supplied paths, mount, or command. Every name below belongs to this
// fresh 0700 fixture; simulated races deliberately preserve every object.
#include "wte_fs_capability.hpp"
#include "wte_sha256.hpp"
#include <array>
#include <cerrno>
#include <filesystem>
#include <functional>
#include <iostream>
#include <optional>
#include <string_view>
#include <utility>
#include <fcntl.h>
#include <linux/fs.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/syscall.h>
#include <unistd.h>
#if !defined(__linux__)
#error "Linux renameat2 micro-fixture only"
#endif
namespace {
using namespace wte::fs;
void require(bool ok,const char* message){if(!ok)throw std::runtime_error(message);}
int checked(int fd,const char* message){require(fd>=0,message);return fd;}
class Fd {
    int value_=-1;
public:
    explicit Fd(int value=-1):value_(value){}
    ~Fd(){if(value_>=0)::close(value_);}
    Fd(const Fd&)=delete;Fd& operator=(const Fd&)=delete;
    Fd(Fd&& o)noexcept:value_(std::exchange(o.value_,-1)){}
    int get()const{return value_;}
};
struct stat info(const Fd& f){struct stat s{};checked(::fstat(f.get(),&s),"fstat self fixture");return s;}
FileStamp object_stamp(const Fd& f){
    const auto s=info(f);require(S_ISREG(s.st_mode)&&s.st_uid==::geteuid()&&s.st_nlink==1&&s.st_size>=0&&s.st_size<=4096,"unsafe self fixture object");
    return {{Host::Linux,{static_cast<U64>(s.st_dev),0},{static_cast<U64>(s.st_ino),0}},static_cast<U64>(s.st_size),static_cast<U64>(s.st_mode&0777),
        {s.st_mtim.tv_sec,s.st_mtim.tv_nsec},{s.st_ctim.tv_sec,s.st_ctim.tv_nsec}};
}
void leaf(const char* name){std::string_view s(name);require(!s.empty()&&s.size()<=64&&s!="."&&s!=".."&&s.find('/')==s.npos,"fixture leaf only");}
void private_dir(const Fd& d){auto s=info(d);require(S_ISDIR(s.st_mode)&&s.st_uid==::geteuid()&&(s.st_mode&0777)==0700,"untrusted self fixture directory");}
class Fixture {
    std::filesystem::path path_;Fd root_;dev_t dev_{};ino_t ino_{};
public:
    Fixture():path_([]{std::array<char,32> pattern{"./.wte-namespace-XXXXXX"};auto* p=::mkdtemp(pattern.data());require(p,"create new self fixture");return std::filesystem::path(p);}()),
        root_(checked(::open(path_.c_str(),O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC),"open own new directory")){
        private_dir(root_);auto s=info(root_);dev_=s.st_dev;ino_=s.st_ino;
    }
    ~Fixture(){
        struct stat s{};if(::lstat(path_.c_str(),&s)!=0||!S_ISDIR(s.st_mode)||s.st_dev!=dev_||s.st_ino!=ino_){std::cerr<<"self fixture directory identity changed; cleanup refused\n";return;}
        std::error_code error;std::filesystem::remove_all(path_,error);if(error)std::cerr<<"self fixture cleanup failed\n";
    }
    Fd child(const char* name){leaf(name);checked(::mkdirat(root_.get(),name,0700),"new own fixture child");Fd f(checked(::openat(root_.get(),name,O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC),"open own child"));private_dir(f);require(info(f).st_dev==dev_,"cross-device child");return f;}
    long magic()const{struct statfs s{};checked(::fstatfs(root_.get(),&s),"own fixture filesystem type");return s.f_type;}
};
struct Observed {FileStamp stamp;std::string sha256,bytes;bool operator==(const Observed&)const=default;};
std::optional<Observed> observe(const Fd& d,const char* name){
    private_dir(d);leaf(name);int fd=::openat(d.get(),name,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);if(fd<0&&errno==ENOENT)return {};
    Fd f(checked(fd,"open own observed leaf"));auto stamp=object_stamp(f);require(stamp.id.volume[0]==static_cast<U64>(info(d).st_dev),"unexpected volume");
    std::string bytes(static_cast<std::size_t>(stamp.bytes),'\0');std::size_t at=0;
    while(at<bytes.size()){auto n=::pread(f.get(),bytes.data()+at,bytes.size()-at,static_cast<off_t>(at));if(n<0&&errno==EINTR)continue;require(n>0,"short own fixture read");at+=static_cast<std::size_t>(n);}
    require(object_stamp(f)==stamp,"observed fixture object drift");Fd again(checked(::openat(d.get(),name,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC),"reopen own observed leaf"));
    require(object_stamp(again)==stamp,"observed fixture path drift");return Observed{stamp,wte::proof::sha256_bytes(bytes),std::move(bytes)};
}
void create(const Fd& d,const char* name,std::string_view data){
    private_dir(d);leaf(name);Fd f(checked(::openat(d.get(),name,O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC,0600),"create exclusive self fixture leaf"));
    while(!data.empty()){auto n=::write(f.get(),data.data(),data.size());if(n<0&&errno==EINTR)continue;require(n>0,"short own fixture write");data.remove_prefix(static_cast<std::size_t>(n));}
    checked(::fsync(f.get()),"sync own fixture data");checked(::fsync(d.get()),"sync own fixture parent");
}
bool moved_exact(const Observed& before,const std::optional<Observed>& after){return after&&same_renamed_object(before.stamp,after->stamp)&&before.sha256==after->sha256&&before.bytes==after->bytes;}
enum class Primitive {NoReplace,Exchange};
// ProvedMoved describes observed single-kernel-step positions ONLY, never an
// Engine commit, complete isolation, crash receipt, or owner approval.
enum class Outcome {ProvedMoved,CollisionNoMove,ConflictHeld,Unsupported,Uncertain};
struct Result {Outcome outcome;std::optional<Observed> from_after,to_after;};
Result step(const Fd& from,const char* source,const Fd& to,const char* target,Primitive primitive,const std::function<void()>& fixture_race={}){
    // Scoped fixture leaves only. A real publisher still needs independently
    // admitted controlled namespace, parent identity and durable intent.
    auto before=observe(from,source),prior=observe(to,target);require(before&&info(from).st_dev==info(to).st_dev,"source must be existing own same-device ordinary file");
    require((primitive==Primitive::Exchange)==prior.has_value(),"unexpected reviewed target existence");
    if(fixture_race)fixture_race(); // deterministic own race between review and kernel call
    const unsigned flags=primitive==Primitive::NoReplace?RENAME_NOREPLACE:RENAME_EXCHANGE;
#ifdef SYS_renameat2
    const auto rc=::syscall(SYS_renameat2,from.get(),source,to.get(),target,flags);
#else
    static_cast<void>(flags);errno=ENOSYS;const long rc=-1;
#endif
    if(rc<0){
        const auto error=errno; // do not substitute plain rename, even unsupported
        if(error==ENOSYS||error==EOPNOTSUPP||error==EINVAL)return {Outcome::Unsupported,{}, {}};
        if(primitive==Primitive::NoReplace&&error==EEXIST){auto f=observe(from,source),t=observe(to,target);return {f==before&&t?Outcome::CollisionNoMove:Outcome::Uncertain,std::move(f),std::move(t)};}
        return {Outcome::Uncertain,{}, {}};
    }
    // This fixture observes success after both fsync calls; production power
    // loss and failure from either sync still require a durable stage receipt.
    if(::fsync(from.get())!=0||::fsync(to.get())!=0)return {Outcome::Uncertain,{}, {}};
    auto f=observe(from,source),t=observe(to,target);Outcome result=Outcome::Uncertain;
    if(primitive==Primitive::NoReplace){
        if(!f&&t)result=moved_exact(*before,t)?Outcome::ProvedMoved:Outcome::ConflictHeld; // actual moved object is still observable, e.g. in retention slot
    }else if(f&&t&&moved_exact(*before,t))result=moved_exact(*prior,f)?Outcome::ProvedMoved:Outcome::ConflictHeld;
    // No cleanup, unlink, swap-back, retry, or journal commit here.
    return {result,std::move(f),std::move(t)};
}
void preserve_move(const Fd& dir,const char* from,const char* to){require(step(dir,from,dir,to,Primitive::NoReplace).outcome==Outcome::ProvedMoved,"self race must preserve original object");}
}
int main(int argc,char**){
    try{
        require(argc==1,"no external paths or options accepted");Fixture fixture;auto live=fixture.child("live"),hold=fixture.child("hold");std::cout<<"fixture statfs magic=0x"<<std::hex<<fixture.magic()<<std::dec<<'\n';
        create(hold,"new","new after image");auto new_before=observe(hold,"new").value();std::optional<Observed> competitor;
        auto collision=step(hold,"new",live,"create-target",Primitive::NoReplace,[&]{create(live,"create-target","competitor creation");competitor=observe(live,"create-target");});
        if(collision.outcome==Outcome::Unsupported){std::cout<<"SKIP no-replace unavailable on this actual volume; no fallback\n";return 77;}
        require(collision.outcome==Outcome::CollisionNoMove&&observe(live,"create-target")==competitor&&observe(hold,"new")==new_before,"create collision clobbered bytes/identity");
        auto moved=step(hold,"new",live,"create-ok",Primitive::NoReplace);require(moved.outcome==Outcome::ProvedMoved&&!observe(hold,"new")&&moved_exact(new_before,observe(live,"create-ok")),"exclusive create move differs");
        std::cout<<"PASS actual NOREPLACE protects competing create at syscall boundary, retains stage; absent target move preserves original identity\n";
        create(hold,"replace-next","prepared after");create(live,"replace-target","reviewed before");auto stage=observe(hold,"replace-next").value(),prior=observe(live,"replace-target").value();
        auto exchange=step(hold,"replace-next",live,"replace-target",Primitive::Exchange);
        if(exchange.outcome==Outcome::Unsupported){std::cout<<"SKIP atomic exchange unavailable on this actual volume; no fallback\n";return 77;}
        require(exchange.outcome==Outcome::ProvedMoved&&moved_exact(stage,observe(live,"replace-target"))&&moved_exact(prior,observe(hold,"replace-next")),"exchange lost reviewed preimage");
        std::cout<<"PASS actual EXCHANGE keeps exact displaced original bytes/inode in private retention slot as well as after-image\n";
        create(live,"race-target","same before bytes");create(hold,"race-next","new after bytes");create(live,"race-other","same before bytes");
        auto original=observe(live,"race-target").value(),other=observe(live,"race-other").value(),replacement=observe(hold,"race-next").value();require(original.stamp.id!=other.stamp.id&&original.sha256==other.sha256,"equal bytes distinct inode precondition");
        auto raced=step(hold,"race-next",live,"race-target",Primitive::Exchange,[&]{preserve_move(live,"race-target","race-old-kept");preserve_move(live,"race-other","race-target");});
        require(raced.outcome==Outcome::ConflictHeld&&moved_exact(other,observe(hold,"race-next"))&&moved_exact(original,observe(live,"race-old-kept"))&&moved_exact(replacement,observe(live,"race-target")),"unexpected actual preimage lost or falsely success");
        // Another own competing writer publishes a later object; no second
        // exchange-back is attempted. Retain every previously observed object.
        preserve_move(live,"race-target","race-after-kept");create(live,"race-target","later external bytes");auto later=observe(live,"race-target");
        require(later&&later->bytes=="later external bytes"&&moved_exact(other,observe(hold,"race-next"))&&moved_exact(replacement,observe(live,"race-after-kept"))&&moved_exact(original,observe(live,"race-old-kept")),"conflict retention did not preserve independent objects");
        std::cout<<"PASS same-byte competing inode exchanged into retention, classified ConflictHeld not success; subsequent writer remains intact (no unsafe automatic swap-back)\n";
        create(live,"delete-target","reviewed deletion preimage");auto deletion=observe(live,"delete-target").value();std::optional<Observed> occupied;
        auto blocked=step(live,"delete-target",hold,"delete-retained",Primitive::NoReplace,[&]{create(hold,"delete-retained","occupied retention");occupied=observe(hold,"delete-retained");});
        require(blocked.outcome==Outcome::CollisionNoMove&&observe(live,"delete-target")==deletion&&observe(hold,"delete-retained")==occupied,"delete clobbered existing retention or removed source");
        auto removed=step(live,"delete-target",hold,"delete-ok",Primitive::NoReplace);require(removed.outcome==Outcome::ProvedMoved&&!observe(live,"delete-target")&&moved_exact(deletion,observe(hold,"delete-ok")),"delete move lost actual preimage");
        std::cout<<"PASS deletion no-clobber protects introduced retention collision, successful move retains actual original, no unlink\n";
        create(live,"delete-race","reviewed old");create(live,"delete-other","competing new");auto old_delete=observe(live,"delete-race").value(),new_delete=observe(live,"delete-other").value();
        auto unexpected=step(live,"delete-race",hold,"unexpected-delete",Primitive::NoReplace,[&]{preserve_move(live,"delete-race","delete-old-kept");preserve_move(live,"delete-other","delete-race");});
        require(unexpected.outcome==Outcome::ConflictHeld&&!observe(live,"delete-race")&&moved_exact(new_delete,observe(hold,"unexpected-delete"))&&moved_exact(old_delete,observe(live,"delete-old-kept")),"unexpected removed object lost or reported as committed");
        std::cout<<"PASS source replacement racing deletion is retained as ConflictHeld, not a proven deletion; no automatic rollback\n";
        return 0;
    }catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}
}
