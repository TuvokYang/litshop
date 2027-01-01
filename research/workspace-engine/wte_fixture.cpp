// Research-only Linux fixture. No API accepts an existing workspace, command,
// external path, driver, network endpoint, or credential. See README.md.
#include <algorithm>
#include <array>
#include <bit>
#include <cerrno>
#include <chrono>
#include <charconv>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <functional>
#include <iostream>
#include <limits>
#include <limits.h>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>
#include "wte_fs_capability.hpp"
#include "wte_sha256.hpp"
#include "wte_host_adapter.hpp"

#if !defined(__linux__)
#error "This research fixture has only a Linux implementation; do not claim native Windows/macOS support."
#endif
#include <fcntl.h>
#include <dirent.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <linux/fs.h>
#include <sys/ioctl.h>
#include <sys/file.h>
#include <sys/wait.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <sys/statvfs.h>
#include <unistd.h>
#ifdef WTE_WITH_SQLITE
#include <sqlite3.h>
#endif

namespace wte {
using U64 = std::uint64_t;
using Path = std::string;
constexpr U64 FILE_LIMIT = 32 * 1024 * 1024;
void require(bool ok, std::string_view message) {
    if (!ok) throw std::runtime_error(std::string(message));
}
[[noreturn]] void sysfail(std::string_view operation) {
    int error = errno;
    throw std::runtime_error(std::string(operation) + ": " + std::strerror(error));
}
int checked(int n, std::string_view operation) {
    if (n < 0) sysfail(operation);
    return n;
}
class Fd {
    int n_ = -1;
public:
    explicit Fd(int n = -1) : n_(n) {}
    ~Fd() { if (n_ >= 0) ::close(n_); }
    Fd(const Fd&) = delete;
    Fd& operator=(const Fd&) = delete;
    Fd(Fd&& f) noexcept : n_(std::exchange(f.n_, -1)) {}
    Fd& operator=(Fd&& f) noexcept {
        if (this != &f) { if (n_ >= 0) ::close(n_); n_ = std::exchange(f.n_, -1); }
        return *this;
    }
    int get() const { return n_; }
};
struct stat stat_fd(const Fd& f) {
    struct stat s{};
    checked(::fstat(f.get(), &s), "fstat");
    return s;
}
bool same_time(timespec a, timespec b) {
    return a.tv_sec == b.tv_sec && a.tv_nsec == b.tv_nsec;
}
struct Stamp {
    dev_t dev; ino_t ino; mode_t mode; off_t size; timespec modified, changed;
    bool operator==(const Stamp& o) const {
        return dev == o.dev && ino == o.ino && mode == o.mode && size == o.size
            && same_time(modified, o.modified) && same_time(changed, o.changed);
    }
};
fs::FileStamp portable_stamp(const Stamp& s) {
    return {{fs::Host::Linux,{static_cast<U64>(s.dev),0},{static_cast<U64>(s.ino),0}},
        static_cast<U64>(s.size),s.mode,
        {s.modified.tv_sec,s.modified.tv_nsec},{s.changed.tv_sec,s.changed.tv_nsec}};
}
Stamp stamp(const Fd& f) {
    auto s = stat_fd(f);
    return {s.st_dev, s.st_ino, s.st_mode & 0777, s.st_size, s.st_mtim, s.st_ctim};
}
struct Metadata {
    mode_t mode; timespec modified; U64 size;
    bool operator==(const Metadata& o) const {
        return mode == o.mode && size == o.size && same_time(modified, o.modified);
    }
};
Metadata metadata(const Fd& f) {
    auto s = stat_fd(f);
    require(s.st_size >= 0 && static_cast<U64>(s.st_size) <= FILE_LIMIT, "fixture file too large");
    return {s.st_mode & 0777, s.st_mtim, static_cast<U64>(s.st_size)};
}
void apply_metadata(const Fd& f, const Metadata& m) {
    require((m.mode & ~0777u) == 0, "unsupported mode");
    checked(::fchmod(f.get(), m.mode), "fchmod");
    timespec times[2]{{0, UTIME_OMIT}, m.modified};
    checked(::futimens(f.get(), times), "futimens");
}
std::vector<std::string> components(std::string_view p) {
    require(!p.empty() && p.size() <= 240 && p.front() != '/', "invalid relative fixture path");
    std::vector<std::string> out;
    while (true) {
        auto slash = p.find('/');
        auto part = p.substr(0, slash);
        require(!part.empty() && part != "." && part != ".." && part.size() <= 80,
                "unsafe path component");
        // Deliberately narrow fixture grammar, not production Unicode policy.
        for (unsigned char c : part)
            require((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')
                || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-',
                "unsupported path character");
        out.emplace_back(part);
        if (slash == std::string_view::npos) break;
        p.remove_prefix(slash + 1);
    }
    return out;
}
class Root {
    Fd fd_;
    dev_t device_;
    Fd duplicate() const {
        return Fd(checked(::fcntl(fd_.get(), F_DUPFD_CLOEXEC, 0), "dup root"));
    }
    void verify_dir(const Fd& f) const {
        auto s = stat_fd(f);
        require(S_ISDIR(s.st_mode) && s.st_dev == device_ && s.st_uid == ::geteuid()
                && (s.st_mode & 0077) == 0, "untrusted fixture directory");
    }
    struct Parent { Fd dir; std::string name; };
    Parent parent(const Path& p, bool create_dirs = false) const {
        auto parts = components(p);
        auto d = duplicate();
        for (std::size_t i = 0; i + 1 < parts.size(); ++i) {
            if (create_dirs && ::mkdirat(d.get(), parts[i].c_str(), 0700) < 0 && errno != EEXIST)
                sysfail("mkdirat");
            Fd next(checked(::openat(d.get(), parts[i].c_str(),
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC), "openat parent"));
            verify_dir(next);
            d = std::move(next);
        }
        return {std::move(d), std::move(parts.back())};
    }
    void verify_file(const Fd& f) const {
        auto s = stat_fd(f);
        require(S_ISREG(s.st_mode) && s.st_dev == device_ && s.st_uid == ::geteuid()
            && s.st_nlink == 1 && !(s.st_mode & (S_ISUID | S_ISGID)),
            "not a private single-link ordinary fixture file");
        static_cast<void>(metadata(f));
    }
public:
    explicit Root(Fd fd) : fd_(std::move(fd)), device_(stat_fd(fd_).st_dev) { verify_dir(fd_); }
    Root(Root&&) noexcept = default;
    Root& operator=(Root&&) noexcept = default;
    Root(const Root&) = delete;
    Root& operator=(const Root&) = delete;
    Root child(const Path& name) const {
        auto p = parent(name);
        checked(::mkdirat(p.dir.get(), p.name.c_str(), 0700), "new fixture directory");
        Root sub(Fd(checked(::openat(p.dir.get(), p.name.c_str(),
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC), "open fresh directory")));
        require(sub.device_ == device_, "cross-device directory");
        return sub;
    }
    Root reopen_child(const Path& name) const {
        auto p = parent(name);
        Root sub(Fd(checked(::openat(p.dir.get(), p.name.c_str(),
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC), "reopen fixture directory")));
        require(sub.device_==device_,"reopened fixture directory crossed device");
        return sub;
    }
    std::string fixture_directory_path() const {
        // SQLite's unix NOFOLLOW VFS rejects procfs magic links. Resolve
        // only our existing pinned private fixture directory, then verify
        // directory identity and use its fixed internal filename. This is
        // not a production FD-relative SQLite VFS or adversarial race proof.
        auto proc="/proc/self/fd/"+std::to_string(fd_.get());
        std::array<char,PATH_MAX> path{};
        auto count=::readlink(proc.c_str(),path.data(),path.size());
        require(count>0&&static_cast<std::size_t>(count)<path.size(),"resolve fixture directory");
        auto resolved=std::string(path.data(),static_cast<std::size_t>(count));
        require(resolved.front()=='/',"fixture directory path not absolute");
        struct stat st{};checked(::lstat(resolved.c_str(),&st),"verify sqlite fixture path");
        auto pinned=stat_fd(fd_);
        require(S_ISDIR(st.st_mode)&&st.st_dev==pinned.st_dev&&st.st_ino==pinned.st_ino
            &&st.st_uid==::geteuid()&&(st.st_mode&0077)==0,"sqlite fixture identity changed");
        return resolved;
    }
    std::string fixture_sqlite_path() const{return fixture_directory_path()+"/journal.sqlite3";}
    U64 available_bytes() const {
        struct statvfs s{};checked(::fstatvfs(fd_.get(),&s),"private storage free-space probe");
        U64 unit=static_cast<U64>(s.f_frsize),available=static_cast<U64>(s.f_bavail);
        require(unit>0,"invalid filesystem free-space unit");
        if(available>std::numeric_limits<U64>::max()/unit)return std::numeric_limits<U64>::max();
        return available*unit;
    }
    std::pair<dev_t, ino_t> identity() const {
        auto s = stat_fd(fd_);
        return {s.st_dev, s.st_ino};
    }
    std::map<Path,U64> fixture_flat_storage_sizes() const {
        // Metadata-only quota accounting in the private version store.
        // Unknown entries are counted (or fail closed), never deleted.
        Fd scanfd(checked(::openat(fd_.get(),".",O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC),"open quota root"));
        int n=checked(::fcntl(scanfd.get(),F_DUPFD_CLOEXEC,0),"duplicate quota root");
        DIR* raw=::fdopendir(n);if(!raw){::close(n);sysfail("fdopendir quota root");}
        struct Close{DIR* value;~Close(){::closedir(value);}} close{raw};
        std::map<Path,U64> files;
        while(true){
            errno=0;auto* item=::readdir(raw);if(!item){if(errno)sysfail("readdir quota root");break;}
            Path leaf=item->d_name;if(leaf=="."||leaf=="..")continue;
            require(components(leaf).size()==1&&files.size()<4096,"version store quota entry bound");
            auto f=open(leaf);require(f.has_value(),"quota file disappeared");
            files.emplace(leaf,metadata(*f).size);
        }
        return files;
    }
    std::vector<Path> fixture_regular_files() const {
        // Bounded nested private fixture scanner. Never follows a directory
        // symlink, special node, mount crossing, or unowned subdirectory.
        std::vector<Path> paths;U64 total=0,entries=0;
        auto scan=[&](auto&& self,const Root& root,const Path& prefix,unsigned depth)->void {
            require(depth<=8,"native stage depth bound");
            Fd scanfd(checked(::openat(root.fd_.get(),".",O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC),
                              "open own scan root"));
            root.verify_dir(scanfd);
            int n=checked(::fcntl(scanfd.get(),F_DUPFD_CLOEXEC,0),"duplicate scan root");
            DIR* raw=::fdopendir(n);
            if(!raw){::close(n);sysfail("fdopendir own stage");}
            struct Close{DIR* value;~Close(){::closedir(value);}} close{raw};
            while(true) {
                errno=0;auto* item=::readdir(raw);
                if(!item){if(errno)sysfail("readdir private stage");break;}
                Path leaf=item->d_name;if(leaf=="."||leaf=="..")continue;
                require(components(leaf).size()==1&&++entries<=256,"native stage entry bound");
                Path path=prefix.empty()?leaf:prefix+"/"+leaf;
                static_cast<void>(components(path));
                struct stat s{};
                checked(::fstatat(root.fd_.get(),leaf.c_str(),&s,AT_SYMLINK_NOFOLLOW),"stat private stage entry");
                if(S_ISDIR(s.st_mode)) {
                    auto sub=root.reopen_child(leaf);
                    require(sub.identity()==std::pair<dev_t,ino_t>{s.st_dev,s.st_ino},"directory identity drift during scan");
                    self(self,sub,path,depth+1);
                }else {
                    require(S_ISREG(s.st_mode),"unsupported native stage file type");
                    auto f=root.open(leaf);require(f&&stamp(*f).dev==s.st_dev&&stamp(*f).ino==s.st_ino,
                        "native stage entry identity drift");
                    auto bytes=metadata(*f).size;require(bytes<=2*1024*1024-total,"native stage byte budget");
                    total+=bytes;paths.push_back(std::move(path));
                }
            }
        };
        scan(scan,*this,"",0);std::sort(paths.begin(),paths.end());return paths;
    }
    std::optional<Fd> open(const Path& name, bool write = false) const {
        auto p = parent(name);
        int n = ::openat(p.dir.get(), p.name.c_str(),
            (write ? O_RDWR : O_RDONLY) | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
        if (n < 0 && errno == ENOENT) return std::nullopt;
        Fd f(checked(n, "openat existing ordinary file"));
        verify_file(f);
        return f;
    }
    Fd create(const Path& name) const {
        auto p = parent(name, true);
        Fd f(checked(::openat(p.dir.get(), p.name.c_str(),
            O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600), "exclusive create"));
        verify_file(f);
        return f;
    }
    bool child_exists(const Path& name) const {
        auto p = parent(name);
        int n = ::openat(p.dir.get(), p.name.c_str(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
        if (n < 0 && errno == ENOENT) return false;
        Fd f(checked(n, "probe fixture child"));
        verify_dir(f);
        return true;
    }
    void move_to(const Path& from, const Root& target, const Path& to) const {
        require(device_ == target.device_, "cross-device publication");
        require(open(from).has_value(), "move source missing");
        static_cast<void>(target.open(to));
        auto f = parent(from), t = target.parent(to);
        checked(::renameat(f.dir.get(), f.name.c_str(), t.dir.get(), t.name.c_str()), "publish renameat");
        checked(::fsync(f.dir.get()), "fsync publication source parent");
        checked(::fsync(t.dir.get()), "fsync publication target parent");
    }
    void rename_file(const Path& from, const Path& to) const {
        auto source = open(from);
        require(source.has_value(), "rename source missing");
        auto target = open(to); // reject links/special nodes before replacement
        static_cast<void>(target);
        auto f = parent(from), t = parent(to);
        checked(::renameat(f.dir.get(), f.name.c_str(), t.dir.get(), t.name.c_str()), "renameat");
        checked(::fsync(f.dir.get()), "fsync source parent");
        checked(::fsync(t.dir.get()), "fsync destination parent");
    }
    void erase(const Path& name) const {
        require(open(name).has_value(), "delete target missing");
        auto p = parent(name);
        checked(::unlinkat(p.dir.get(), p.name.c_str(), 0), "unlinkat");
        checked(::fsync(p.dir.get()), "fsync deleted parent");
    }
    void flush_parent(const Path& name) const {
        auto p = parent(name);
        checked(::fsync(p.dir.get()), "fsync parent");
    }
    // Only fixture test helpers create internal hostile entries. Never
    // follow them or traverse a caller-supplied path.
    void fixture_symlink(const Path& name, const Path& target) const {
        auto p = parent(name);
        static_cast<void>(components(target));
        checked(::symlinkat(target.c_str(), p.dir.get(), p.name.c_str()), "fixture symlink");
    }
    void fixture_hardlink(const Path& name, const Path& target) const {
        auto p = parent(name), t = parent(target);
        checked(::linkat(t.dir.get(), t.name.c_str(), p.dir.get(), p.name.c_str(), 0), "fixture hardlink");
    }
    void fixture_remove_link(const Path& name) const {
        auto p = parent(name);
        checked(::unlinkat(p.dir.get(), p.name.c_str(), 0), "fixture unlink link");
    }
};
class Fixture {
    std::filesystem::path root_;
    dev_t device_{};
    ino_t inode_{};
public:
    Fixture() {
        // The single entry point always creates a new 0700 fixture under its
        // current directory. It accepts no existing path. CTest uses a
        // dedicated build directory, and the manual test uses a fresh temp.
        std::array<char, 32> pattern{};
        std::strcpy(pattern.data(), "./.wte-fixture-XXXXXX");
        char* made = ::mkdtemp(pattern.data());
        if (!made) sysfail("mkdtemp");
        root_ = made;
        struct stat s{};
        checked(::lstat(root_.c_str(), &s), "lstat new fixture");
        require(S_ISDIR(s.st_mode) && s.st_uid == ::geteuid() && (s.st_mode & 0777) == 0700,
                "fixture directory not private");
        device_=s.st_dev;inode_=s.st_ino;
    }
    ~Fixture() {
        // Only our unguessable, newly-created owner-private root; filesystem
        // remove_all does not follow symlinks, including test entries.
        struct stat current{};
        if (::lstat(root_.c_str(), &current) != 0 || !S_ISDIR(current.st_mode)
            || current.st_dev != device_ || current.st_ino != inode_) {
            std::cerr << "fixture identity changed; refusing path cleanup\n";
            return;
        }
        std::error_code error;
        std::filesystem::remove_all(root_, error);
        if (error) std::cerr << "fixture cleanup failed: " << error.message() << '\n';
    }
    Root get() const {
        return Root(Fd(checked(::open(root_.c_str(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC),
            "open own fixture root")));
    }
    long filesystem_type() const {
        struct statfs s{};
        checked(::statfs(root_.c_str(), &s), "statfs");
        return s.f_type;
    }
};
void write_all(const Fd& f, const char* p, std::size_t n) {
    while (n) {
        auto done = ::write(f.get(), p, n);
        if (done < 0 && errno == EINTR) continue;
        if (done <= 0) sysfail("write");
        p += done; n -= static_cast<std::size_t>(done);
    }
}
std::size_t read_at(const Fd& f, char* p, std::size_t len, off_t offset) {
    std::size_t done = 0;
    while (done < len) {
        auto n = ::pread(f.get(), p + done, len - done, offset + static_cast<off_t>(done));
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) sysfail("pread");
        if (!n) break;
        done += static_cast<std::size_t>(n);
    }
    return done;
}
bool bytes_equal(const Fd& a, const Fd& b) {
    const auto x = stamp(a), y = stamp(b);
    if (x.size != y.size) return false;
    std::array<char, 64 * 1024> aa{}, bb{};
    for (off_t off = 0; off < x.size;) {
        auto n = static_cast<std::size_t>(std::min<off_t>(x.size - off, aa.size()));
        if (read_at(a, aa.data(), n, off) != n || read_at(b, bb.data(), n, off) != n)
            return false;
        if (std::memcmp(aa.data(), bb.data(), n) != 0) return false;
        off += static_cast<off_t>(n);
    }
    return stamp(a) == x && stamp(b) == y;
}
std::string read_text(const Root& r, const Path& path) {
    auto f = r.open(path);
    require(f.has_value(), "fixture read missing");
    std::string s(static_cast<std::size_t>(metadata(*f).size), '\0');
    require(read_at(*f, s.data(), s.size(), 0) == s.size(), "short fixture read");
    return s;
}
void write_new(const Root& r, const Path& path, std::string_view data) {
    auto f = r.create(path);
    write_all(f, data.data(), data.size());
    checked(::fsync(f.get()), "fsync fixture data");
    r.flush_parent(path);
}
void overwrite(const Root& r, const Path& path, std::string_view data) {
    auto f = r.open(path, true);
    require(f.has_value(), "fixture overwrite missing");
    checked(::ftruncate(f->get(), 0), "fixture truncate");
    write_all(*f, data.data(), data.size());
    checked(::fsync(f->get()), "fsync overwritten fixture");
}
using CopyStats=fs::CopyStats;
class LinuxCopyPrimitive {
public:
    using Handle=Fd;
    struct Target { const Root& root;const Path& path; };
    fs::Proof inspect(const Fd& fd) const {
        auto actual=stat_fd(fd);
        auto valid=S_ISREG(actual.st_mode)&&actual.st_size>=0
            &&static_cast<U64>(actual.st_size)<=FILE_LIMIT;
        Stamp raw{actual.st_dev,actual.st_ino,actual.st_mode&0777,actual.st_size,actual.st_mtim,actual.st_ctim};
        return {portable_stamp(raw),static_cast<U64>(actual.st_nlink),valid,
            actual.st_uid==::geteuid()&&!(actual.st_mode&(S_ISUID|S_ISGID)),valid};
    }
    fs::Strategy plan(const Target& target,const fs::Proof& source) const {
        auto volume=target.root.identity().first;
        fs::CapabilityFacts facts{fs::Host::Linux};facts.host_admitted=true;
        facts.local_same_volume=source.stamp.id.volume[0]==static_cast<U64>(volume);
        facts.checked_ordinary_metadata=source.safe();return fs::choose(facts);
    }
    bool bound(const Target& target,const Fd& fd) const {
        auto opened=target.root.open(target.path);
        return opened&&inspect(*opened).stamp.id==inspect(fd).stamp.id;
    }
    fs::CloneAttempt<Fd> try_clone(const Fd& src,const Target& target,const fs::Proof& before,fs::Strategy strategy) const {
        require(strategy==fs::Strategy::LinuxFiclone,"unexpected Linux strategy");
        auto dst=target.root.create(target.path);
        auto proof=inspect(dst);fs::validate_fresh(before,proof);
        require(bound(target,dst)&&inspect(src)==before,"target/source changed before clone");
        auto outcome=fs::CloneOutcome::Success;
        if(::ioctl(dst.get(),FICLONE,src.get())!=0) {
            // Known not-supported replies only. EINVAL may be malformed or
            // unsupported; do not hide an ambiguous failure as fallback.
            int e=errno;
            outcome=(e==EOPNOTSUPP||e==ENOTTY||e==EXDEV||e==ENOSYS)
                ?fs::CloneOutcome::Unsupported:fs::CloneOutcome::Failed;
        }
        return {outcome,std::move(dst),proof.stamp.id};
    }
    Fd stream_target(const Target& target,fs::CloneAttempt<Fd>&& attempt,const fs::Proof& before) const {
        if(!attempt.owned_target) {
            require(!attempt.owned_identity,"missing owned clone handle");
            return target.root.create(target.path);
        }
        auto dst=std::move(*attempt.owned_target);auto proof=inspect(dst);
        require(attempt.owned_identity&&proof.safe()&&proof.stamp.id==*attempt.owned_identity
            &&proof.stamp.id!=before.stamp.id&&bound(target,dst),
            "unsupported clone left untrusted target");
        checked(::ftruncate(dst.get(),0),"reset owned failed clone");
        return dst;
    }
    U64 stream(const Fd& src,const Fd& dst,U64 bytes) const {
        require(::lseek(dst.get(),0,SEEK_SET)==0,"stream destination seek");
        std::array<char,64*1024> buffer{};
        for(U64 off=0;off<bytes;) {
            auto n=static_cast<std::size_t>(std::min<U64>(bytes-off,buffer.size()));
            require(read_at(src,buffer.data(),n,static_cast<off_t>(off))==n,"source changed during stream");
            write_all(dst,buffer.data(),n);off+=n;
        }
        return bytes;
    }
    void flush(const Fd& dst) const { checked(::fsync(dst.get()),"fsync verified copy"); }
    bool equal_bytes(const Fd& a,const Fd& b) const { return bytes_equal(a,b); }
};
class Copier {
    bool force_copy_;
    LinuxCopyPrimitive primitive_;
public:
    CopyStats stats;
    explicit Copier(bool force_copy):force_copy_(force_copy){}
    Fd duplicate(const Fd& src,const Root& root,const Path& target) {
        return fs::verified_copy(primitive_,src,LinuxCopyPrimitive::Target{root,target},force_copy_,stats);
    }
};
// Standard SHA-256 for the isolated byte-proof fixture. Production should use
// its maintained crypto provider; the test uses a bounded existing FD only.
using wte::proof::sha256_bytes;
std::string sha256_fd(const Fd& source){
    auto before=stamp(source);auto size=metadata(source).size;
    require(size<=FILE_LIMIT,"hash FD bound");std::string bytes(static_cast<std::size_t>(size),'\0');
    require(read_at(source,bytes.data(),bytes.size(),0)==bytes.size()&&stamp(source)==before,"hash source changed");
    auto digest=sha256_bytes(bytes);require(stamp(source)==before,"hash source drift");return digest;
}
bool hash_shape(std::string_view hash){
    return hash.size()==64&&std::all_of(hash.begin(),hash.end(),[](char c){return (c>='0'&&c<='9')||(c>='a'&&c<='f');});
}
using VersionId = U64;
using VersionRef = std::optional<VersionId>;
struct Version { Metadata metadata; Stamp sealed; };
struct StoragePolicy {
    U64 max_version_bytes=std::numeric_limits<U64>::max();
    U64 max_staged_post_bytes=std::numeric_limits<U64>::max();
    U64 free_floor{};
    bool reuse_identical{}; // optional conservative exact metadata/bytes reuse
};
class StorageDenied:public std::runtime_error {
public: explicit StorageDenied(const char* reason):std::runtime_error(reason){}
};
struct StorageStats {U64 retained_versions{},retained_bytes{},draft_versions{},draft_bytes{},pinned_drafts{},unknown_files{},unknown_bytes{};};
struct GcReport {U64 draft_files{},draft_bytes{},stage_files{},stage_bytes{},pinned{},changed{};};
struct DraftLedger {std::map<VersionId,U64> pins;};
class DraftHold {
    std::shared_ptr<DraftLedger> state_;
    std::set<VersionId> ids_;
public:
    explicit DraftHold(std::shared_ptr<DraftLedger> state):state_(std::move(state)){}
    DraftHold(const DraftHold&)=delete;DraftHold& operator=(const DraftHold&)=delete;
    void add(VersionId id){if(ids_.insert(id).second)++state_->pins[id];}
    ~DraftHold(){
        for(auto id:ids_){auto hit=state_->pins.find(id);if(hit!=state_->pins.end()&&--hit->second==0)state_->pins.erase(hit);}
    }
};
class Versions {
    Root root_;
    Copier& copy_;
    std::map<VersionId, Version> entries_;
    VersionId next_id_ = 1;
    std::set<VersionId> permanently_retained_;
    std::shared_ptr<DraftLedger> draft_ledger_=std::make_shared<DraftLedger>();
    StoragePolicy policy_;
    void check_free(const Root& root,U64 bytes)const {
        U64 available=root.available_bytes();
        if(available<policy_.free_floor||bytes>available-policy_.free_floor)
            throw StorageDenied("private filesystem available space below required headroom");
    }

    static Path name(VersionId id) { return "v-" + std::to_string(id); }
    U64 disk_logical_bytes()const{
        U64 used=0;
        for(const auto& [path,size]:root_.fixture_flat_storage_sizes()) {
            static_cast<void>(path);require(size<=std::numeric_limits<U64>::max()-used,"storage size overflow");used+=size;
        }
        return used;
    }
public:
    Versions(Root root, Copier& copy,StoragePolicy policy={}) : root_(std::move(root)), copy_(copy),policy_(policy) {}
    VersionId capture(const Fd& source) {
        auto m=metadata(source);auto source_stamp=stamp(source);
        if(policy_.reuse_identical) {
            // Exact metadata shortlist, then full bytes and pinned source
            // stamps. Never merge only by size, mtime, path or inode.
            for(const auto& [id,v]:entries_)if(v.metadata==m) {
                auto previous=open_verified(id);
                if(bytes_equal(source,previous)&&stamp(source)==source_stamp)return id;
            }
        }
        auto used=bytes();
        if(policy_.max_version_bytes!=std::numeric_limits<U64>::max())used=std::max(used,disk_logical_bytes());
        if(used>policy_.max_version_bytes||m.size>policy_.max_version_bytes-used)
            throw StorageDenied("protected version logical byte quota exhausted");
        check_free(root_,m.size);
        require(stamp(source)==source_stamp,"capture source changed");
        VersionId id = next_id_++;
        while (root_.open(name(id))) id = next_id_++; // never delete unknown orphan by name
        auto out = copy_.duplicate(source, root_, name(id));
        require(metadata(source)==m,"source metadata changed while sealing");
        // Read-only by this API; the ordinary owner is not a containment
        // boundary. Production needs separate inaccessible host storage.
        checked(::fchmod(out.get(), 0400), "seal version");
        checked(::fsync(out.get()), "fsync version");
        root_.flush_parent(name(id));
        entries_.emplace(id, Version{m, stamp(out)});
        return id;
    }
    Fd open_verified(VersionId id) const {
        const auto& v = entries_.at(id);
        auto f = root_.open(name(id));
        require(f.has_value() && stamp(*f) == v.sealed, "sealed lower version drift");
        return std::move(*f);
    }
    Metadata describe(VersionId id) const { return entries_.at(id).metadata; }
    const Version& record(VersionId id) const { return entries_.at(id); }
    void register_known(VersionId id, Version value) {
        require(id > 0 && id < (1ULL << 63), "invalid persisted version");
        auto [it, inserted] = entries_.emplace(id, value);
        require(inserted || (it->second.metadata == value.metadata && it->second.sealed == value.sealed),
                "persisted version identity mismatch");
        static_cast<void>(open_verified(id));
        permanently_retained_.insert(id); // every durable frame reference survives GC
        next_id_ = std::max(next_id_, id + 1);
    }
    bool equal(VersionRef id, const std::optional<Fd>& file) const {
        if (!id) return !file;
        if (!file) return false;
        const auto& m = entries_.at(*id).metadata;
        if (!(metadata(*file) == m)) return false;
        auto archived = open_verified(*id);
        return bytes_equal(archived, *file);
    }
    void materialize(VersionId id, const Root& target, const Path& path) {
        auto source = open_verified(id);
        check_free(target,entries_.at(id).metadata.size);
        auto out = copy_.duplicate(source,target,path);
        apply_metadata(out, entries_.at(id).metadata);
        checked(::fsync(out.get()), "fsync materialized version");
        target.flush_parent(path);
        require(equal(id, target.open(path)), "materialized file differs");
    }
    void retain(VersionRef id){if(id){require(entries_.contains(*id),"unknown retained version");permanently_retained_.insert(*id);}}
    std::shared_ptr<DraftHold> hold()const{return std::make_shared<DraftHold>(draft_ledger_);}
    void set_policy(StoragePolicy p){policy_=p;}
    U64 available()const{return root_.available_bytes();}
    void check_stage(const Root& staging,U64 bytes)const{
        if(bytes>policy_.max_staged_post_bytes)throw StorageDenied("publication staging logical byte quota exhausted");
        check_free(staging,bytes);
    }
    StorageStats stats()const {
        StorageStats s;
        for(const auto& [id,v]:entries_) {
            if(permanently_retained_.contains(id)){++s.retained_versions;s.retained_bytes+=v.metadata.size;}
            else {
                ++s.draft_versions;s.draft_bytes+=v.metadata.size;
                if(draft_ledger_->pins.contains(id))++s.pinned_drafts;
            }
        }
        std::set<Path> known;
        for(const auto& [id,v]:entries_){static_cast<void>(v);known.insert(name(id));}
        for(const auto& [path,size]:root_.fixture_flat_storage_sizes())if(!known.contains(path)){
            ++s.unknown_files;s.unknown_bytes+=size;
        }
        return s;
    }
    GcReport collect_unreferenced_drafts(const std::function<bool()>& guard) {
        GcReport report;
        for(auto it=entries_.begin();it!=entries_.end();) {
            auto id=it->first;const auto v=it->second;
            if(permanently_retained_.contains(id)){++it;continue;}
            if(draft_ledger_->pins.contains(id)){++report.pinned;++it;continue;}
            require(guard(),"journal changed before draft GC");
            try {
                auto f=root_.open(name(id));
                // Unknown files and changed stamps are never removed,
                // even if the private internal generated name looks valid.
                if(!f||stamp(*f)!=v.sealed){++report.changed;++it;continue;}
                require(guard(),"journal changed before draft GC");
                root_.erase(name(id));++report.draft_files;report.draft_bytes+=v.metadata.size;
                it=entries_.erase(it);
            }catch(const std::exception&){++report.changed;++it;}
        }
        return report;
    }
    void fixture_change_draft_stamp(VersionId id) {
        require(entries_.contains(id)&&!permanently_retained_.contains(id)&&!draft_ledger_->pins.contains(id),
            "cannot tamper referenced fixture version");
        auto f=root_.open(name(id));require(f.has_value(),"draft missing");
        checked(::fchmod(f->get(),0600),"fixture draft metadata drift");checked(::fsync(f->get()),"fixture draft drift fsync");
    }
    U64 count() const { return entries_.size(); }
    U64 bytes() const {
        U64 total = 0;
        for (const auto& [id, v] : entries_) { static_cast<void>(id); total += v.metadata.size; }
        return total; // logical history bytes, not physical CoW allocation
    }
};
struct Head {
    VersionRef version;
    std::optional<Stamp> live;
    U64 revision{}; // last published path generation, including missing tombstones
    bool operator==(const Head&)const=default;
};
struct RebaseWitness { U64 original_base{};std::map<Path,Head> dependencies; };
struct AdoptedBefore {Head head;std::string sha256;};
// An exact typed replacement found bytes already equal. Existing file
// identity remains a prerequisite until the no-file-effect observation is
// recorded; an ordinary untracked file is not adopted into version history.
struct NoEffectWitness {
    Path path;Head before;std::string sha256;
    bool operator==(const NoEffectWitness&)const=default;
};
class Engine;
class ExistingReview {
    friend class Engine;
    const Engine* owner;
    U64 base;
    Path path;
    Stamp expected;
    std::string sha256;
    ExistingReview(const Engine* o,U64 g,Path p,Stamp s,std::string digest):
        owner(o),base(g),path(std::move(p)),expected(s),sha256(std::move(digest)){}
public:
    ExistingReview(const ExistingReview&)=delete;
    ExistingReview& operator=(const ExistingReview&)=delete;
    ExistingReview(ExistingReview&& o)noexcept:
        owner(std::exchange(o.owner,nullptr)),base(o.base),path(std::move(o.path)),expected(o.expected),sha256(std::move(o.sha256)){}
};
enum class ExistingAction {Delete,Replace,Rename};
struct Delta { Path path; VersionRef before, after; };
enum class Intent { Typed, ExecNet };
// The view exposes typed logical operations, NOT ordinary filesystem paths.
// Internal upper names never depend on model or workspace paths.
struct ViewStats { U64 opens{}, baseline_checks{}, copyups{}, copyup_bytes{}, lower_reads{}; };
struct Slot {
    enum class Kind { Absent, Lower, Upper } kind = Kind::Absent;
    VersionId version{};
    Path blob;
    static Slot lower(VersionId id) { return {Kind::Lower, id, {}}; }
    static Slot upper(Path name) { return {Kind::Upper, 0, std::move(name)}; }
};
class View {
    Root upper_;
    Path directory_;
    Versions* versions_;
    ViewStats* stats_;
    U64 next_blob_ = 0;
    std::map<Path, Slot> overlay_; // tombstones + refs + new/modified bytes
    mutable std::set<Path> dependencies_; // complete observed typed read/write set
    std::set<Path> protected_rename_targets_;
    bool frozen_{};
    U64 base;
    Intent intent;
    std::map<Path, Head> expected;
    friend class Engine;
    friend class NativeStage;
    Slot resolve(const Path& p) const {
        require(versions_ != nullptr && !frozen_, "view is closed or frozen");
        static_cast<void>(components(p));
        dependencies_.insert(p);
        if (auto it = overlay_.find(p); it != overlay_.end()) return it->second;
        if (auto it = expected.find(p); it != expected.end() && it->second.version)
            return Slot::lower(*it->second.version);
        return {};
    }
    Fd upper_file(const Slot& slot) const {
        require(slot.kind == Slot::Kind::Upper, "not upper");
        auto file = upper_.open(slot.blob);
        require(file.has_value(), "upper blob missing");
        return std::move(*file);
    }
    Fd open_slot(const Slot& slot) const {
        if (slot.kind == Slot::Kind::Lower) return versions_->open_verified(slot.version);
        return upper_file(slot);
    }
    Path blob_name() { return "upper-" + std::to_string(++next_blob_); }
    Slot copy_up(const Path& path) {
        auto s = resolve(path);
        require(s.kind != Slot::Kind::Absent, "replace target missing");
        if (s.kind == Slot::Kind::Upper) {
            static_cast<void>(upper_file(s));
            return s;
        }
        auto blob = blob_name();
        versions_->materialize(s.version, upper_, blob);
        ++stats_->copyups;
        stats_->copyup_bytes += versions_->describe(s.version).size;
        auto result = Slot::upper(blob);
        overlay_[path] = result;
        return result;
    }
public:
    View(Root upper, Path name, Versions& versions, ViewStats& stats, U64 generation,
         Intent mode, std::map<Path, Head> baseline)
        : upper_(std::move(upper)), directory_(std::move(name)), versions_(&versions),
          stats_(&stats), base(generation), intent(mode), expected(std::move(baseline)) {}
    bool exists(const Path& path) const {
        auto s = resolve(path);
        if (s.kind == Slot::Kind::Absent) return false;
        static_cast<void>(open_slot(s));
        return true;
    }
    std::string read(const Path& path) const {
        auto s = resolve(path);
        require(s.kind != Slot::Kind::Absent, "logical read missing");
        if (s.kind == Slot::Kind::Lower) ++stats_->lower_reads;
        auto f = open_slot(s);
        auto before = stamp(f);
        std::string data(static_cast<std::size_t>(metadata(f).size), '\0');
        require(read_at(f, data.data(), data.size(), 0) == data.size() && stamp(f) == before,
                "short or changing logical read");
        return data;
    }
    Metadata describe(const Path& path) const {
        auto s = resolve(path);
        require(s.kind != Slot::Kind::Absent, "logical metadata missing");
        auto fd = open_slot(s);
        return s.kind == Slot::Kind::Lower ? versions_->describe(s.version) : metadata(fd);
    }
    void replace(const Path& path, std::string_view data) {
        require(data.size() <= FILE_LIMIT, "replacement exceeds fixture limit");
        auto s = copy_up(path);
        overwrite(upper_, s.blob, data);
    }
    void set_metadata(const Path& path,mode_t mode,timespec modified) {
        require(intent==Intent::Typed && (mode&~0777u)==0,"unsupported metadata operation");
        auto slot=copy_up(path);auto fd=upper_.open(slot.blob,true);
        require(fd.has_value(),"metadata target missing");
        auto m=metadata(*fd);m.mode=mode;m.modified=modified;
        apply_metadata(*fd,m);checked(::fsync(fd->get()),"sync view metadata");
    }
    void create(const Path& path, std::string_view data) {
        require(resolve(path).kind == Slot::Kind::Absent && data.size() <= FILE_LIMIT,
                "logical create collision or size limit");
        auto blob = blob_name();
        write_new(upper_, blob, data);
        overlay_[path] = Slot::upper(blob);
    }
    void erase(const Path& path) {
        require(exists(path), "logical delete missing");
        overlay_[path] = {};
    }
    void rename(const Path& from, const Path& to) {
        require(from != to && exists(from), "logical rename source missing or self");
        static_cast<void>(exists(to)); // reject invalid target; absence is legal
        auto s = resolve(from);
        // A typed rename of a protected source must publish both endpoints,
        // even if the destination did not exist. An unrelated ordinary
        // output rename never silently enters history.
        auto original_source=expected.find(from),original_target=expected.find(to);
        if(intent==Intent::Typed&&((original_source!=expected.end()&&original_source->second.version)
             ||protected_rename_targets_.contains(from))
             &&(original_target==expected.end()||!original_target->second.version))
            protected_rename_targets_.insert(to);
        overlay_[to] = s; // immutable ref or existing upper; no data copy
        overlay_[from] = {};
    }
    std::size_t overlay_rows() const { return overlay_.size(); }
    std::size_t baseline_rows() const { return expected.size(); }
    void fixture_bad_link(const Path& path, const Path& target, bool hard) {
        auto s = copy_up(path);
        auto t = copy_up(target);
        upper_.erase(s.blob);
        if (hard) upper_.fixture_hardlink(s.blob, t.blob);
        else upper_.fixture_symlink(s.blob, t.blob);
    }
};
// The persisted manifest supports verified close/reopen during this Engine
// lifetime only. The original transaction journal is not yet durable;
// accepting an old checkpoint into a new Engine would be unsafe.
struct SavedView {
    Path directory;
    std::pair<dev_t, ino_t> root_identity;
    U64 base, next_blob;
    Intent intent;
    std::map<Path, Head> expected;
    std::map<Path, Slot> overlay;
    std::set<Path> dependencies,protected_rename_targets;
    std::map<Path, Stamp> upper_stamps;
    std::string manifest;
};
enum class EffectKind { ProtectedChange,ProtectedDelete,ProvenMoveToProtected,ProvenMoveToNew,OrdinaryOutput };
struct FileEffect {
    Path path;EffectKind kind;std::optional<Path> origin;
    std::optional<std::pair<U64,U64>> staged_move_id=std::nullopt; // internal matched dev/inode, not UI
};
struct NativeEvidence {
    // Evidence of this fixed fixture's known child/descendant terminal
    // receipt and bounded net comparison, never native MXC admission.
    bool hint_available{},hint_incomplete{};
    U64 advisory_events{};
    std::vector<FileEffect> effects;
    bool complete_known_base=true;
    std::vector<Path> selected_inputs; // existing immutable input scope, not full native read set
};
struct Pending {
    U64 base;
    Intent intent;
    std::vector<Delta> changes;
    std::optional<NativeEvidence> native=std::nullopt;
    std::shared_ptr<DraftHold> drafts={};
    std::map<Path,AdoptedBefore> adopted={}; // explicit later mutation only, never an ordinary creation
    std::optional<NoEffectWitness> no_effect=std::nullopt;
};
struct Operation {
    U64 id;
    Intent intent;
    U64 committed_generation;
    std::vector<Delta> changes;
    bool undone = false;
    U64 undo_generation = 0;
    std::optional<U64> merged_from_base;
    std::optional<NativeEvidence> native=std::nullopt;
};
struct Event {
    U64 operation, generation;
    std::string actor, action, state;
    std::optional<U64> reversal_of;
    std::chrono::system_clock::time_point at;
    std::optional<U64> merged_from_base;
    std::optional<NativeEvidence> native=std::nullopt;
};
class Engine;
class ReviewedRebase {
    friend class Engine;
    const Engine* owner_;
    std::string actor_;
    Pending pending_;
    RebaseWitness witness_;
    ReviewedRebase(const Engine* owner,std::string actor,Pending p,RebaseWitness w)
        :owner_(owner),actor_(std::move(actor)),pending_(std::move(p)),witness_(std::move(w)){}
public:
    ReviewedRebase(const ReviewedRebase&)=delete;
    ReviewedRebase& operator=(const ReviewedRebase&)=delete;
    ReviewedRebase(ReviewedRebase&& o) noexcept:owner_(std::exchange(o.owner_,nullptr)),
        actor_(std::move(o.actor_)),pending_(std::move(o.pending_)),witness_(std::move(o.witness_)){}
    U64 original_base()const{return witness_.original_base;}
    U64 reviewed_generation()const{return pending_.base;}
};
#include "wte_native_effect.inc"
#include "wte_durable.inc"
// Stable hexadecimal conversion for this private typed-driver proof. The
// version ID is a scoped canonical numeric Engine ref, not a new authority.
template<std::size_t N> std::string host_hex(const std::array<std::uint8_t,N>& value){
    constexpr char symbols[]="0123456789abcdef";std::string out;out.reserve(2*N);for(auto byte:value){out.push_back(symbols[byte>>4]);out.push_back(symbols[byte&15]);}return out;
}
template<std::size_t N> std::array<std::uint8_t,N> host_unhex(std::string_view value){
    require(value.size()==N*2,"invalid host hex size");std::array<std::uint8_t,N> out{};
    auto nibble=[](char c)->unsigned{require((c>='0'&&c<='9')||(c>='a'&&c<='f'),"invalid host hex");return static_cast<unsigned>(c<='9'?c-'0':c-'a'+10);};
    for(std::size_t i=0;i<N;++i)out[i]=static_cast<std::uint8_t>(nibble(value[2*i])*16+nibble(value[2*i+1]));
    return out;
}
host::Id host_version_id(VersionId id){
    require(id>0,"unknown engine version identity");host::Id result{};result[0]='W';result[1]='T';result[2]='E';result[3]='V';for(unsigned i=0;i<8;++i)result[8+i]=static_cast<std::uint8_t>((id>>(8*i))&255);return result;
}
RecoveryOwner recovery_owner(const host::Binding& b){
    require(host::valid(b),"invalid current recovery owner");return {host_hex(b.workspace),b.subject==host::Subject::Study?"study":"chat",host_hex(b.subject_id),host_hex(b.actor),
        b.task?host_hex(*b.task):"",host_hex(b.session),host_hex(b.lease),b.project_revision,b.policy_revision,b.writer_epoch};
}
host::Binding host_origin_binding(const HostRequest& h){
    require(h.subject_kind=="study"||h.subject_kind=="chat","invalid origin subject");
    return {h.subject_kind=="study"?host::Subject::Study:host::Subject::IndependentChat,host_unhex<16>(h.workspace),host_unhex<16>(h.subject),host_unhex<16>(h.actor),
        host_unhex<16>(h.session),host_unhex<16>(h.lease),h.task.empty()?std::optional<host::Id>{}:std::optional<host::Id>{host_unhex<16>(h.task)},h.project_revision,h.policy_revision,h.writer_epoch};
}
class Engine {
    Root live_;
    Root views_;
    Versions versions_;
    Copier& copy_;
    ViewStats view_stats_;
    std::map<Path, Head> heads_;
    std::map<U64, Operation> originals_;
    std::vector<Event> events_;
    HostIndex host_requests_; // derived from the SAME verified frames
    std::map<U64,std::string> host_operation_requests_; // derived only; bounded event paging, no second journal
    std::map<U64,RecoveryOwner> host_recovery_event_owners_; // exact existing durable admission -> event ordinal
    std::shared_ptr<const void> timeline_instance_=std::make_shared<const unsigned char>(0);
    U64 timeline_projected_bytes_{};
    bool timeline_projection_pending_=false,timeline_projection_faulted_=false,timeline_replaying_=false;
    bool fixture_interrupt_timeline_terminal_=false; // research fault injection only
    std::map<std::string,std::vector<host::Change>> host_change_projection_; // immutable prepared delta projection, rebuilt from authority
    std::map<U64,std::map<Path,U64>> host_dependency_revisions_; // derived at original/host reversal terminals; no second log
    U64 generation_ = 0, next_view_ = 0, next_operation_ = 0, next_stage_ = 0;
    bool recovery_required_ = false;
    std::unique_ptr<JournalPort> journal_;
    std::optional<Publication> prepared_;
    std::vector<TerminalStageReceipt> committed_stage_receipts_; // exact durable terminal delete receipts only
    std::vector<RecoveryAdmission> recovery_admissions_; // read-only projection of actual same-journal admission events
    U64 next_recovery_review_{};
    Fault fault_ = Fault::None;
    const Root& stage_root() const { return journal_ ? journal_->storage() : live_; }
    static U64 now_ms() {
        return static_cast<U64>(std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::system_clock::now().time_since_epoch()).count());
    }
    // This watermark only fences the derived read projection. Never change
    // the original JournalPort append, receipt or authorization semantics.
    // A later append cannot hide a missing projection of earlier durable
    // evidence. Only a complete verified reopen/replay clears the latch.
    void append_projected_frame(Wire&& frame){
        require(journal_!=nullptr,"projected frame requires journal");
        if(timeline_projection_pending_||timeline_projected_bytes_!=journal_->size())timeline_projection_faulted_=true;
        timeline_projection_pending_=true;
        journal_->append(std::move(frame));
    }
    void finish_timeline_projection(){
        if(!journal_||timeline_replaying_)return;
        if(!timeline_projection_pending_)timeline_projection_faulted_=true;
        if(!timeline_projection_faulted_)timeline_projected_bytes_=journal_->size();
        timeline_projection_pending_=false;
    }
    void project_host_operation(const HostRequest& h,U64 operation,U64 generation,std::string_view state){
        project_host(host_requests_,h,operation,generation,state);
        auto [known,inserted]=host_operation_requests_.emplace(operation,h.request_id);
        require(inserted||known->second==h.request_id,"host operation request projection differs");
    }
    void remember_recovery_event_owner(const RecoveryAdmission& a){
        require(!events_.empty()&&events_.back().operation==a.operation&&events_.back().actor==a.owner.actor&&
            events_.back().state=="recovery_admitted"&&host_operation_requests_.at(a.operation)==a.request_id,
            "host recovery event identity differs");
        require(host_recovery_event_owners_.emplace(events_.size(),a.owner).second,"duplicate recovery event projection");
    }
    host::Digest timeline_head(const host::Binding& current)const{
        require(journal_&&host::valid(current)&&!timeline_projection_pending_&&!timeline_projection_faulted_&&
            timeline_projected_bytes_==journal_->size()&&host_operation_requests_.size()==host_requests_.size()&&
            host_recovery_event_owners_.size()==recovery_admissions_.size(),"timeline authority unavailable or replay projection incomplete");
        auto [device,inode]=journal_->storage().identity();auto scope=recovery_owner(current);
        Wire w;w.str("wte:fixture:timeline-head:v1");w.put(static_cast<U64>(device));w.put(static_cast<U64>(inode));w.put(journal_->size());
        w.put(generation_);w.put(next_operation_);w.put(events_.size());
        w.str(scope.workspace);w.str(scope.subject_kind);w.str(scope.subject);w.str(scope.actor);w.str(scope.task);w.str(scope.session);w.str(scope.lease);
        w.put(scope.project_revision);w.put(scope.policy_revision);w.put(scope.writer_epoch);
        return host_unhex<32>(sha256_bytes(w.bytes));
    }
    static host::TimelineState timeline_state(std::string_view state){
        if(state=="prepared")return host::TimelineState::Prepared;
        if(state=="committed")return host::TimelineState::Committed;
        if(state=="conversation_only")return host::TimelineState::ConversationOnly;
        if(state=="conflict")return host::TimelineState::Conflict;
        if(state=="recovery_required")return host::TimelineState::RecoveryRequired;
        if(state=="storage_blocked")return host::TimelineState::StorageBlocked;
        if(state=="prepare_failed")return host::TimelineState::PrepareFailed;
        if(state=="recovery_admitted")return host::TimelineState::RecoveryAdmitted;
        throw std::runtime_error("unknown host timeline phase");
    }
    static host::Binding timeline_recovery_actor(const RecoveryOwner& o){
        require(o.subject_kind=="study"||o.subject_kind=="chat","invalid recovery timeline scope");
        host::Binding actor{o.subject_kind=="study"?host::Subject::Study:host::Subject::IndependentChat,
            host_unhex<16>(o.workspace),host_unhex<16>(o.subject),host_unhex<16>(o.actor),host_unhex<16>(o.session),host_unhex<16>(o.lease),
            o.task.empty()?std::optional<host::Id>{}:std::optional<host::Id>{host_unhex<16>(o.task)},o.project_revision,o.policy_revision,o.writer_epoch};
        require(host::valid(actor),"invalid timeline recovery actor");return actor;
    }
    host::TimelineEvent timeline_event(U64 ordinal,const Event& event,const HostIndexEntry& row)const{
        const auto& h=row.request;require(row.operation==event.operation,"foreign timeline operation");
        auto origin=host_origin_binding(h);auto actor=origin;host::TimelineAction action;
        auto phase=timeline_state(event.state);auto current=timeline_state(row.state);
        if(phase==host::TimelineState::RecoveryAdmitted){
            auto o=host_recovery_event_owners_.find(ordinal);
            require(event.action=="recover_continue"&&!event.reversal_of&&o!=host_recovery_event_owners_.end()&&
                event.actor==o->second.actor,"missing verified recovery actor");
            actor=timeline_recovery_actor(o->second);action=host::TimelineAction::RecoveryContinue;
        }else{
            require(event.actor==h.actor&&event.action==host_action(h)&&event.reversal_of.value_or(0)==host_original(h),"host event origin/action changed");
            if(h.reversal)action=h.reversal->direction=="undo"?host::TimelineAction::Undo:host::TimelineAction::Redo;
            else if(h.checkpoint)action=host::TimelineAction::Checkpoint;
            else if(h.view)action=host::TimelineAction::PublishView;
            else action=host::TimelineAction::Operation;
        }
        const auto at=std::chrono::duration_cast<std::chrono::milliseconds>(event.at.time_since_epoch()).count();
        require(at>=0,"invalid timeline event time");
        host::TimelineEvent result{ordinal,event.operation,h.base,event.generation,static_cast<U64>(at),host_unhex<16>(h.request_id),
            origin,actor,action,phase,current,h.reversal?std::optional<U64>{h.reversal->original_operation}:std::nullopt,{},{}};
        if(phase==host::TimelineState::Prepared||phase==host::TimelineState::Committed){
            auto values=host_change_projection_.find(h.request_id);
            require(values!=host_change_projection_.end(),"missing replayed host change projection");
            auto counts=host::effect_counts(values->second);
            if(phase==host::TimelineState::Prepared)result.reviewed=counts;else result.published=counts;
        }
        require(host::valid_timeline_event(result,origin),"invalid authoritative timeline row");return result;
    }
    void memory_event(U64 id,U64 generation,std::string_view actor,std::string_view action,
                      std::string_view state,std::optional<U64> reversal,U64 at,std::optional<U64> merged_from=std::nullopt,
                      std::optional<NativeEvidence> native=std::nullopt) {
        require(at<=static_cast<U64>(std::numeric_limits<std::int64_t>::max()/1000000),"journal event time invalid");
        if(state=="committed"&&std::exchange(fixture_interrupt_timeline_terminal_,false))throw std::runtime_error("fixture interrupted post-durable timeline terminal projection");
        events_.push_back({id,generation,std::string(actor),std::string(action),std::string(state),
                           reversal,std::chrono::system_clock::time_point(std::chrono::milliseconds(at)),merged_from,std::move(native)});
        // A recovery admission also has an independent exact actor map;
        // that frame completes projection only after its owner is recorded.
        if(state!="recovery_admitted")finish_timeline_projection();
    }
    static std::optional<U64> get_id(Wire& w) {
        auto id=w.get(); if(id) return id; return std::nullopt;
    }
    void ensure_fault(Fault point) const {
        if(fault_==point) ::_exit(77); // fixture child process termination, no destructor
    }
    std::optional<Stamp> current(const Path& path) const {
        auto f = live_.open(path);
        return f ? std::optional<Stamp>(stamp(*f)) : std::nullopt;
    }
    bool stamp_still(const Path& path, const Head& known) const {
        try {
            if (known.live != current(path)) return false;
            if (known.version) static_cast<void>(versions_.open_verified(*known.version));
            return true;
        } catch (const std::exception&) { return false; }
    }
    bool still(const Path& path, VersionRef expected) const {
        try {
            auto found = heads_.find(path);
            Head known = found == heads_.end() ? Head{} : found->second;
            auto f = live_.open(path);
            auto actual = f ? std::optional<Stamp>(stamp(*f)) : std::nullopt;
            return known.version == expected && known.live == actual && versions_.equal(expected, f);
        } catch (const std::exception&) {
            return false; // unsafe types, links, missing parent, etc.
        }
    }
    Head known_head(const Path& path) const {
        auto found=heads_.find(path);return found==heads_.end()?Head{}:found->second;
    }
    bool rebase_checks(const RebaseWitness& witness,const std::set<Path>& publishing={}) const {
        if(witness.original_base>=generation_||witness.dependencies.empty())return false;
        // Other actor commits update the ledger, but untracked outside edits
        // to ANY known protected head make the new reviewed merge unsafe.
        for(const auto& [path,head]:heads_)
            if(!publishing.contains(path)&&!stamp_still(path,head))return false;
        for(const auto& [path,original]:witness.dependencies) {
            if(original.revision>witness.original_base||known_head(path)!=original)return false;
            if(!publishing.contains(path)&&!still(path,original.version))return false;
        }
        return true;
    }
    bool native_heads_current(const std::set<Path>& publishing={})const {
        for(const auto& [path,head]:heads_)
            if(!publishing.contains(path)&&!stamp_still(path,head))return false;
        return true;
    }
    bool native_scope_current(const NativeEvidence& e)const {
        // Tag-1 research journal was whole-known flat and did not record
        // selected names. Tag-2 requires the explicit current input set.
        if(e.selected_inputs.empty())return e.complete_known_base;
        U64 present=0;
        for(const auto& [path,head]:heads_){static_cast<void>(path);if(head.version)++present;}
        if(e.complete_known_base!=(present==e.selected_inputs.size()))return false;
        for(const auto& path:e.selected_inputs)if(!known_head(path).version)return false;
        return true;
    }
    static std::optional<U64> original_base_of(const Publication& p) {
        return p.rebase ? std::optional<U64>(p.rebase->original_base):std::nullopt;
    }
    std::optional<host::VersionRef> typed_version_projection(VersionRef ref){
        if(!ref)return {};
        Wire metadata;metadata.str("wte:host:sealed-version:v1");put_ref(metadata,ref,versions_);
        auto file=versions_.open_verified(*ref);return host::VersionRef{host_version_id(*ref),host_unhex<32>(sha256_fd(file)),host_unhex<32>(sha256_bytes(metadata.bytes)),versions_.describe(*ref).size};
    }
    std::vector<host::Change> typed_change_projection(const HostRequest& request,const std::vector<Delta>& changes,const std::map<Path,AdoptedBefore>& adopted){
        std::vector<host::Change> result;result.reserve(changes.size());
        for(const auto& d:changes){
            auto prior=known_head(d.path);if(auto old=adopted.find(d.path);old!=adopted.end())prior=old->second.head;
            require(prior.version==d.before,"typed preview prior mismatch");
            // If dependency closure was independently reviewed, classify the
            // exact selected paths only; never classify by filename heuristic.
            const auto kind=request.dependency&&std::binary_search(request.dependency->selected.begin(),request.dependency->selected.end(),d.path)?host::FileClass::Dependency:host::FileClass::Protected;
            result.push_back({d.path,typed_version_projection(d.before),typed_version_projection(d.after),prior.revision,kind});
        }
        return result;
    }
    void remember_host_changes(const Publication& p){
        if(!p.host)return;
        auto changes=typed_change_projection(*p.host,deltas(p),p.adopted);
        require(host_change_projection_.emplace(p.host->request_id,std::move(changes)).second,"duplicate host prepared delta projection");
    }
    void host_scope(const HostRequest& h)const{
        validate_host(h);
        if(!host_requests_.empty()){const auto& prior=host_requests_.begin()->second.request;
            require(prior.workspace==h.workspace&&prior.subject_kind==h.subject_kind&&prior.subject==h.subject,"foreign host workspace/subject");}
    }
    const HostIndexEntry& host_original_entry(const HostRequest& host)const{
        require(host.reversal.has_value(),"host reversal missing original");const auto& reversal=*host.reversal;
        auto found=host_requests_.find(reversal.original_request);require(found!=host_requests_.end()&&found->second.operation==reversal.original_operation&&
            found->second.state=="committed"&&!found->second.request.reversal&&!found->second.request.checkpoint&&
            found->second.request.workspace==host.workspace&&found->second.request.subject==host.subject&&found->second.request.subject_kind==host.subject_kind,"host reversal exact original missing");return found->second;
    }
    std::optional<HostDependency> host_reversed_dependency(const HostRequest& host)const{
        auto dep=host_original_entry(host).request.dependency;
        if(dep&&host.reversal->direction=="undo"){std::swap(dep->compatibility_before,dep->compatibility_after);std::swap(dep->root_before,dep->root_after);}
        return dep;
    }
    std::vector<Path> host_selected_paths(const HostRequest& h)const{
        if(h.dependency)return h.dependency->selected;
        if(h.view)return h.view->selected;
        if(h.reversal){const auto& original=host_original_entry(h).request;if(original.view)return original.view->selected;}
        return {};
    }
    std::vector<Delta> host_reversal_changes(const HostRequest& host,bool physical)const{
        const auto& original=host_original_entry(host);const auto& op=originals_.at(original.operation);const bool undo=host.reversal->direction=="undo";
        require(host.base==generation_&&op.intent==Intent::Typed&&!op.native&&host.dependency==host_reversed_dependency(host),"host reversal scope or dependency root changed");
        require(undo?!op.undone:op.undone,"host reversal lineage state changed");
        if(undo){for(const auto& d:op.changes)require(known_head(d.path).revision==op.committed_generation,"host undo superseded path revision");}
        else require(op.undo_generation==generation_,"host redo stale generation");
        auto selected=host_selected_paths(host);
        if(!selected.empty()){
            const auto& revisions=host_dependency_revisions_.at(original.operation);
            require(revisions.size()==selected.size(),"host dependency revision coverage missing");
            for(const auto& path:selected){auto known=revisions.find(path);require(known!=revisions.end()&&known_head(path).revision==known->second&&
                (!physical||stamp_still(path,known_head(path))),"host dependency later actor or physical drift");}
        }
        auto changes=op.changes;if(undo)for(auto& d:changes)std::swap(d.before,d.after);
        require(!physical||validate(changes),"host reversal before image changed");return changes;
    }
    void remember_host_dependency_terminal(const Publication& p){
        if(!p.host)return;
        auto selected=host_selected_paths(*p.host);if(selected.empty())return;
        std::map<Path,U64> revisions;for(const auto& path:selected)revisions.emplace(path,known_head(path).revision);
        host_dependency_revisions_.insert_or_assign(p.reversal_of.value_or(p.operation),std::move(revisions));
    }
    void append_host_ref(Wire& w,VersionRef ref){
        put_ref(w,ref,versions_);if(ref)w.str(sha256_fd(versions_.open_verified(*ref)));
    }
    std::string typed_view_base_digest(const std::map<Path,Head>& baseline,U64 generation){
        require(baseline.size()<=4096,"typed view baseline bound");Wire w;w.str("wte:typed-view:base:v1");w.put(generation);w.put(baseline.size());
        for(const auto& [path,head]:baseline){w.str(path);put_ref(w,head.version,versions_);put_optional_stamp(w,head.live);w.put(head.revision);if(head.version)static_cast<void>(versions_.open_verified(*head.version));}
        return sha256_bytes(w.bytes);
    }
    std::string host_selected_root(const std::vector<Path>& selected,std::string_view compatibility,const std::vector<Delta>& changes,
        const std::map<Path,AdoptedBefore>& adopted,bool after,bool* touched=nullptr){
        require(!selected.empty()&&selected.size()<=256&&hash_shape(compatibility),"invalid selected dependency scope");
        Wire root;root.str("wte:dependency:verified-selected:v1");root.str(compatibility);root.put(selected.size());Path previous_path;
        for(const auto& path:selected){
            static_cast<void>(components(path));require(previous_path.empty()||previous_path<path,"selected scope not unique/sorted");previous_path=path;
            auto found=std::find_if(changes.begin(),changes.end(),[&](const Delta& d){return d.path==path;});
            auto previous=known_head(path).version;if(auto adopt=adopted.find(path);adopt!=adopted.end())previous=adopt->second.head.version;
            auto next=previous;if(found!=changes.end()){require(found->before==previous,"dependency exact prior differs");next=found->after;if(touched)*touched=true;}
            // A previously known tombstone is an exact missing selected slot,
            // not permission to enroll arbitrary untracked names.
            require(previous||next||heads_.contains(path),"dependency selection unknown both sides");root.str(path);append_host_ref(root,after?next:previous);
        }
        return sha256_bytes(root.bytes);
    }
    std::pair<std::string,std::string> host_dependency_roots(const HostDependency& dep,const std::vector<Delta>& changes,const std::map<Path,AdoptedBefore>& adopted){
        bool touched=false;auto before=host_selected_root(dep.selected,dep.compatibility_before,changes,adopted,false,&touched);
        auto after=host_selected_root(dep.selected,dep.compatibility_after,changes,adopted,true);require(touched,"dependency transition lacks selected changed path");return {std::move(before),std::move(after)};
    }
    std::string typed_view_seal_digest(const HostViewWitness& view,const std::vector<Delta>& changes,const std::optional<HostDependency>& dep,U64 generation){
        require(changes.size()<=4096,"view delta bound");Wire w;w.str("wte:typed-view:seal:v1");w.str(view.view_id);w.str(view.base_digest);w.put(generation);
        w.str(view.compatibility);w.str(view.dependency_root);w.put(view.selected.size());for(const auto& p:view.selected)w.str(p);
        w.put(dep?1:0);if(dep){w.str(dep->compatibility_before);w.str(dep->compatibility_after);w.str(dep->root_before);w.str(dep->root_after);}
        w.put(changes.size());for(const auto& d:changes){w.str(d.path);append_host_ref(w,d.before);append_host_ref(w,d.after);}
        require(w.bytes.size()<=JOURNAL_FRAME_LIMIT,"view seal digest bound");return sha256_bytes(w.bytes);
    }
    void verify_host_view(const HostRequest& h,const std::vector<Delta>& changes,const std::map<Path,AdoptedBefore>& adopted){
        if(!h.view)return;
        const auto& view=*h.view;require(adopted.empty()&&view.base_digest==typed_view_base_digest(heads_,generation_),"view reviewed base mismatch");
        bool touched=false;require(host_selected_root(view.selected,view.compatibility,changes,{},false,&touched)==view.dependency_root&&touched==h.dependency.has_value(),"view selected origin/transition mismatch");
        require(typed_view_seal_digest(view,changes,h.dependency,generation_)==view.sealed_effect,"view actual sealed effect mismatch");
    }
    bool host_dependency_current(const std::optional<HostRequest>& host,const std::set<Path>& publishing={})const{
        if(!host)return true;
        // Strict typed view admission currently uses complete known physical
        // baseline as conservative dependency/read fence (not watcher-based).
        if(host->view&&!native_heads_current(publishing))return false;
        for(const auto& path:host_selected_paths(*host))if(!publishing.contains(path)&&!stamp_still(path,known_head(path)))return false;
        return true;
    }
    bool no_effect_logical(const NoEffectWitness& proof)const {
        try {
            if(!proof.before.live||!hash_shape(proof.sha256))return false;
            static_cast<void>(components(proof.path));
            if(!proof.before.version)return proof.before.revision==0&&!heads_.contains(proof.path);
            return known_head(proof.path)==proof.before&&sha256_fd(versions_.open_verified(*proof.before.version))==proof.sha256;
        }catch(const std::exception&){return false;}
    }
    bool no_effect_current(const NoEffectWitness& proof)const {
        // Historical replay checks only the logical evidence above. This
        // physical check belongs at review/admission and final event release.
        try {
            if(!no_effect_logical(proof))return false;
            auto f=live_.open(proof.path);
            return f&&stamp(*f)==*proof.before.live&&sha256_fd(*f)==proof.sha256&&stamp(*f)==*proof.before.live&&current(proof.path)==proof.before.live;
        }catch(const std::exception&){return false;}
    }
    std::string host_review_digest(HostRequest h,const std::vector<Delta>& changes,const std::map<Path,AdoptedBefore>& adopted){
        // Actual sealed protected refs, exact prior logical/physical proof and
        // scope metadata bind the owner review. No user-supplied after image.
        validate_host(h,false);require(h.base==generation_&&h.checkpoint==changes.empty()&&changes.size()<=4096,"host review base/action mismatch");
        verify_host_view(h,changes,adopted);
        if(h.no_effect)require(adopted.empty()&&no_effect_logical(*h.no_effect),"no-effect logical identity differs");
        if(h.dependency){auto roots=host_dependency_roots(*h.dependency,changes,adopted);require(h.dependency->root_before==roots.first&&h.dependency->root_after==roots.second,"dependency reviewed roots differ");}
        h.review_digest.clear();Wire w;w.str("wte:host:exact-review:v1");put_host(w,h);w.put(changes.size());Path previous;
        for(const auto& d:changes){
            require(previous.empty()||previous<d.path,"host change order not unique");previous=d.path;
            auto prior=known_head(d.path);auto old=adopted.find(d.path);if(old!=adopted.end())prior=old->second.head;
            require(prior.version==d.before&&d.before!=d.after,"host review prior or delta differs");
            w.str(d.path);append_host_ref(w,d.before);append_host_ref(w,d.after);put_optional_stamp(w,prior.live);w.put(prior.revision);w.put(old!=adopted.end()?1:0);
            if(old!=adopted.end())w.str(old->second.sha256);
        }
        require(w.bytes.size()<=JOURNAL_FRAME_LIMIT,"host review digest bound");return sha256_bytes(w.bytes);
    }
    void event(U64 id, std::string_view actor, std::string_view action, std::string_view state,
               std::optional<U64> reversal_of = std::nullopt,std::optional<NativeEvidence> native=std::nullopt,std::optional<HostRequest> host=std::nullopt) {
        // Final observation before append, never a filesystem mutation. A
        // competing writer changing the source since admission is a conflict,
        // not conversation_only. Does not assert future external immutability.
        if(host&&host->no_effect&&state=="conversation_only"&&!no_effect_current(*host->no_effect))state="conflict";
        auto at=now_ms();
        if(journal_) {
            Wire w; w.put(static_cast<U64>(native?Record::NativeCheckpoint:Record::SimpleEvent)); w.put(id); w.put(generation_);
            w.str(actor); w.str(action); w.str(state); w.put(reversal_of.value_or(0)); w.put(at);
            if(native)put_native(w,*native);
            try { append_projected_frame(with_host(std::move(w),host)); } catch(...) { recovery_required_=true;throw; }
        }
        if(host)project_host_operation(*host,id,generation_,state);
        memory_event(id,generation_,actor,action,state,reversal_of,at,std::nullopt,std::move(native));
    }
    bool validate(const std::vector<Delta>& changes,const std::map<Path,AdoptedBefore>& adopted={}) const {
        try{
            std::set<Path> checked_adoptions;
            for(const auto& d:changes){
                auto it=adopted.find(d.path);
                if(it==adopted.end()){if(!still(d.path,d.before))return false;continue;}
                const auto& proof=it->second;
                auto live=live_.open(d.path);
                if(heads_.contains(d.path)||!d.before||d.before!=proof.head.version||!proof.head.live||!live
                    ||stamp(*live)!=*proof.head.live||!hash_shape(proof.sha256)||!versions_.equal(d.before,live)
                    ||sha256_fd(*live)!=proof.sha256||sha256_fd(versions_.open_verified(*d.before))!=proof.sha256
                    ||stamp(*live)!=*proof.head.live||!checked_adoptions.insert(d.path).second)return false;
            }
            return checked_adoptions.size()==adopted.size();
        }catch(const std::exception&){return false;}
    }
    Path stage_name(const Path& path) {
        Path candidate;
        do {
            auto s=path.rfind('/');
            candidate=journal_ ? "stage-"+std::to_string(++next_stage_)
                : (s==std::string::npos ? "" : path.substr(0,s+1))+".wte-stage-"+std::to_string(++next_stage_);
        } while(stage_root().open(candidate));
        return candidate;
    }
    void put_prepared(Publication& p) {
        // Conservatively retain every referenced version BEFORE possibly
        // uncertain fsync. Pending/durable/revert history is never GC'd.
        for(const auto& r:p.receipts){versions_.retain(r.delta.before);versions_.retain(r.delta.after);}
        if(p.rebase)for(const auto& [path,head]:p.rebase->dependencies){static_cast<void>(path);versions_.retain(head.version);}
        auto at=now_ms();
        if(journal_) {
            Wire w; w.put(static_cast<U64>(p.rebase?Record::PreparedRebase:p.native?Record::PreparedNative:!p.adopted.empty()?Record::PreparedExisting:Record::Prepared)); w.put(p.operation); w.put(p.base);
            w.put(static_cast<U64>(p.intent)); w.str(p.actor); w.str(p.action);
            w.put(p.reversal_of.value_or(0)); w.put(at); w.put(p.receipts.size());
            for(const auto& r:p.receipts) {
                w.str(r.delta.path); put_ref(w,r.delta.before,versions_); put_ref(w,r.delta.after,versions_);
                put_optional_stamp(w,r.before_stamp); w.str(r.staging); put_stamp(w,r.move_stamp);
            }
            if(p.rebase) {
                w.put(p.rebase->original_base);w.put(p.rebase->dependencies.size());
                for(const auto& [path,head]:p.rebase->dependencies) {
                    w.str(path);put_ref(w,head.version,versions_);put_optional_stamp(w,head.live);w.put(head.revision);
                }
            }
            if(p.native)put_native(w,*p.native);
            if(!p.adopted.empty()){
                w.put(p.adopted.size());for(const auto& [path,proof]:p.adopted){w.str(path);w.str(proof.sha256);}
            }
            auto frame=with_host(std::move(w),p.host);p.prepared_digest=sha256_bytes(frame.bytes);append_projected_frame(std::move(frame));
        }
        if(p.host){project_host_operation(*p.host,p.operation,p.base,"prepared");remember_host_changes(p);}
        memory_event(p.operation,p.base,p.actor,p.action,"prepared",p.reversal_of,at,original_base_of(p),p.native);
    }
    static std::vector<Delta> deltas(const Publication& p) {
        std::vector<Delta> result;
        for(const auto& r:p.receipts) result.push_back(r.delta);
        return result;
    }
    void advance_original(const Publication& p) {
        if(p.action=="operation") {
            require(!p.reversal_of && originals_.emplace(p.operation,
                Operation{p.operation,p.intent,generation_,deltas(p),false,0,original_base_of(p),p.native}).second,"duplicate original");
        } else {
            require(p.reversal_of.has_value(),"reversal lacks original");
            auto& o=originals_.at(*p.reversal_of);
            if(p.action=="undo") {
                require(!o.undone,"undo replayed");
                o.undone=true; o.undo_generation=generation_;
            } else {
                require(p.action=="redo" && o.undone,"invalid redo");
                o.undone=false; o.committed_generation=generation_;
            }
        }
    }
    enum class Position { Before, After, Conflict };
    Position position(const PathReceipt& r) const {
        // Classify the exact staged inode/receipt, not merely equal bytes.
        // Delete publishes by moving original inode into isolated journal
        // staging so missing target alone never proves our deletion.
        try {
            auto live=live_.open(r.delta.path), stage=stage_root().open(r.staging);
            auto live_stamp=live ? std::optional<Stamp>(stamp(*live)) : std::nullopt;
            if(live_stamp==r.before_stamp && versions_.equal(r.delta.before,live)) {
                if(r.delta.after && stage && stamp(*stage)==r.move_stamp && versions_.equal(r.delta.after,stage))
                    return Position::Before;
                if(!r.delta.after && !stage) return Position::Before;
            }
            if(r.delta.after && live && !stage && same_renamed_inode(r.move_stamp,*live_stamp)
                && versions_.equal(r.delta.after,live)) return Position::After;
            if(!r.delta.after && !live && stage && same_renamed_inode(r.move_stamp,stamp(*stage))
                && versions_.equal(r.delta.before,stage)) return Position::After;
        } catch(const std::exception&) {}
        return Position::Conflict;
    }
    RecoveryPathObservation observe_recovery_path(const PathReceipt& r)const {
        const auto where=position(r);require(where!=Position::Conflict,"unproved pending path position");
        RecoveryPathObservation o;o.path=r.delta.path;o.applied=where==Position::After;
        auto inspect=[&](const Root& root,const Path& path,std::optional<Stamp>& st,std::string& digest){
            auto f=root.open(path);if(f){st=stamp(*f);digest=sha256_fd(*f);require(stamp(*f)==*st,"recovery observation changed during read");}
            auto again=root.open(path);require((again?std::optional<Stamp>{stamp(*again)}:std::nullopt)==st,"recovery observed path identity changed");
        };
        inspect(live_,r.delta.path,o.live,o.live_sha);inspect(stage_root(),r.staging,o.stage,o.stage_sha);
        require(position(r)==where,"pending position changed while observing");return o;
    }
    std::vector<RecoveryPathObservation> observe_recovery(const Publication& p)const {
        std::set<Path> publishing;for(const auto& r:p.receipts)publishing.insert(r.delta.path);
        require(p.host&&native_heads_current(publishing)&&host_dependency_current(p.host,publishing),"recovery protected/dependency state changed");
        std::vector<RecoveryPathObservation> observations;observations.reserve(p.receipts.size());
        for(const auto& r:p.receipts)observations.push_back(observe_recovery_path(r));
        require(native_heads_current(publishing)&&host_dependency_current(p.host,publishing),"recovery unchanged protected/dependency state drift");return observations;
    }
    bool recovery_positions_current(const Publication& p,const std::vector<RecoveryPathObservation>& expected)const {
        try{return journal_&&journal_->unchanged()&&observe_recovery(p)==expected;}
        catch(const std::exception&){return false;}
    }
    void recovery_owner_scope(const Publication& p,const RecoveryOwner& owner)const {
        require(p.host&&p.intent==Intent::Typed&&!p.rebase&&!p.native,"only host typed pending recovery is supported");
        const auto& h=*p.host;
        require(owner.workspace==h.workspace&&owner.subject_kind==h.subject_kind&&owner.subject==h.subject&&owner.project_revision==h.project_revision&&
            owner.policy_revision>=h.policy_revision&&owner.lease!=h.lease&&owner.writer_epoch>h.writer_epoch,"fresh recovery owner scope required");
        for(const auto& old:recovery_admissions_)if(old.operation==p.operation)require(owner.lease!=old.owner.lease&&owner.writer_epoch>old.owner.writer_epoch,"recovery requires a new owner lease/epoch after prior admission");
    }
    void verify_recovery(const RecoveryAdmission& a,const Publication& p,U64 prefix){
        recovery_owner_scope(p,a.owner);auto original=host_requests_.find(a.request_id);
        require(p.host&&a.request_id==p.host->request_id&&original!=host_requests_.end()&&original->second.request==*p.host&&original->second.operation==p.operation&&
            (original->second.state=="prepared"||original->second.state=="recovery_required")&&a.operation==p.operation&&a.base==p.base&&a.base==generation_&&
            a.prefix_bytes==prefix&&hash_shape(p.prepared_digest)&&a.prepared_digest==p.prepared_digest&&a.head_digest==typed_view_base_digest(heads_,generation_)&&
            a.review_digest==recovery_review_digest(a)&&a.observations.size()==p.receipts.size(),"recovery binding differs from current pending authority");
        for(const auto& old:recovery_admissions_)require(old.review_id!=a.review_id,"duplicate recovery review identity");
        auto sha=[&](VersionRef v){return v?sha256_fd(versions_.open_verified(*v)):std::string{};};
        for(std::size_t i=0;i<p.receipts.size();++i){const auto& r=p.receipts[i];const auto& o=a.observations[i];
            require(o.path==r.delta.path,"recovery position path mismatch");const auto prior=sha(r.delta.before),after=sha(r.delta.after);
            if(!o.applied)require(o.live==r.before_stamp&&o.live_sha==prior&&o.stage==(r.delta.after?std::optional<Stamp>{r.move_stamp}:std::nullopt)&&o.stage_sha==after,"recovery before position differs from journal");
            else if(r.delta.after)require(o.live&&same_renamed_inode(r.move_stamp,*o.live)&&o.live_sha==after&&!o.stage&&o.stage_sha.empty(),"recovery applied replacement evidence differs");
            else require(!o.live&&o.live_sha.empty()&&o.stage&&same_renamed_inode(r.move_stamp,*o.stage)&&o.stage_sha==prior,"recovery applied deletion evidence differs");
        }
    }
    void clean_committed_staging(const std::vector<TerminalStageReceipt>& receipts) const {
        // Exact terminal stage stamp was captured after successful delete
        // move, before durable COMMIT. Do not infer it from pre-rename ctime.
        for(const auto& terminal:receipts) {
            const auto& r=terminal.original;
            try {
                auto f=stage_root().open(r.staging);
                if(f && stamp(*f)==terminal.terminal_stamp && versions_.equal(r.delta.before,f))
                    stage_root().erase(r.staging);
            } catch(const std::exception&) { /* never convert committed to failed */ }
        }
    }
    bool finish_prepared(const std::function<bool()>& guard={},const RecoveryAdmission* recovery=nullptr) {
        require(prepared_.has_value() && prepared_->base==generation_,"invalid pending publication");
        auto& p=*prepared_;
        std::set<Path> publishing;
        for(const auto& r:p.receipts)publishing.insert(r.delta.path);
        auto expected=recovery?recovery->observations:std::vector<RecoveryPathObservation>{};
        auto recovery_current=[&]{return !recovery||recovery_positions_current(p,expected);};
        if((p.rebase&&!rebase_checks(*p.rebase,publishing))||(p.native&&!native_heads_current(publishing))||!host_dependency_current(p.host,publishing)||(guard&&!guard())||!recovery_current()) {
            recovery_required_=true;event(p.operation,p.actor,p.action,"recovery_required",p.reversal_of,std::nullopt,p.host);return false;
        }
        // Entire batch is inspected first; no mutation if any before/after
        // proof is missing, tampered, unsafe, or unexpectedly concurrent.
        for(const auto& r:p.receipts) if(position(r)==Position::Conflict) {
            recovery_required_=true;
            event(p.operation,p.actor,p.action,"recovery_required",p.reversal_of,std::nullopt,p.host);
            return false;
        }
        recovery_required_=true;
        try {
            std::size_t published=0;
            for(const auto& r:p.receipts) {
                require(!p.rebase||rebase_checks(*p.rebase,publishing),"rebase dependency drift during publication");
                require(!p.native||native_heads_current(publishing),"native protected state drift during publication");
                require(host_dependency_current(p.host,publishing)&&(!guard||guard())&&recovery_current(),"host dependency, recovery observation or guard changed during publication");
                auto where=position(r);
                require(where!=Position::Conflict,"path drift during publication");
                if(where==Position::Before) {
                    if(r.delta.after) stage_root().move_to(r.staging,live_,r.delta.path);
                    else live_.move_to(r.delta.path,stage_root(),r.staging);
                    require(position(r)==Position::After,"post image or receipt differs");
                    if(recovery){auto actual=observe_recovery_path(r);require(actual.applied,"recovery moved path lacks after observation");expected.at(published)=std::move(actual);}
                }
                ++published;
                if(published==1) ensure_fault(Fault::AfterFirstPublish);
                if(published==2) ensure_fault(Fault::AfterSecondPublish);
            }
            ensure_fault(Fault::AfterAllPublish);
            // Recheck every path including previously published paths before
            // recording a terminal receipt. Do not invoke operation producer.
            require(!p.rebase||rebase_checks(*p.rebase,publishing),"rebase dependency drift before terminal");
            require(!p.native||native_heads_current(publishing),"native protected state drift before terminal");
            require(host_dependency_current(p.host,publishing)&&(!guard||guard())&&recovery_current(),"host dependency, recovery observation or guard changed before terminal");
            std::map<Path,Head> post;std::vector<TerminalStageReceipt> terminal_staging;
            for(const auto& r:p.receipts) {
                require(position(r)==Position::After,"path drift before terminal record");
                post.emplace(r.delta.path,Head{r.delta.after,current(r.delta.path),generation_+1});
                if(!r.delta.after){
                    auto f=stage_root().open(r.staging);
                    require(f&&same_renamed_inode(r.move_stamp,stamp(*f))&&versions_.equal(r.delta.before,f),
                        "delete staging changed before terminal stamp");
                    terminal_staging.push_back({r,stamp(*f)});
                }
            }
            auto at=now_ms();
            if(journal_) {
                Wire w; w.put(static_cast<U64>(terminal_staging.empty()?Record::Committed:Record::CommittedWithStaging)); w.put(p.operation); w.put(generation_+1);
                w.put(at); w.put(post.size());
                for(const auto& [path,head]:post) {
                    w.str(path); w.put(head.version.value_or(0)); put_optional_stamp(w,head.live);
                }
                if(!terminal_staging.empty()){
                    w.put(terminal_staging.size());
                    for(const auto& r:terminal_staging){w.str(r.original.staging);put_stamp(w,r.terminal_stamp);}
                }
                append_projected_frame(with_host(std::move(w),p.host)); // no acknowledged commit before fsync
            }
            ensure_fault(Fault::AfterCommit);
            for(const auto& [path,head]:post) heads_[path]=head;
            ++generation_; advance_original(p);remember_host_dependency_terminal(p);
            if(p.host)project_host_operation(*p.host,p.operation,generation_,"committed");
            memory_event(p.operation,generation_,p.actor,p.action,"committed",p.reversal_of,at,original_base_of(p),p.native);
            if(journal_)committed_stage_receipts_.insert(committed_stage_receipts_.end(),terminal_staging.begin(),terminal_staging.end());
            clean_committed_staging(terminal_staging);
            prepared_.reset(); recovery_required_=false;
            return true;
        } catch(...) {
            // A failed journal append may have torn the tail. Do not try
            // appending another record or guess the terminal state.
            recovery_required_=true;
            throw;
        }
    }
    bool apply(U64 id, const std::vector<Delta>& changes, std::string_view actor, std::string_view action,
               Intent intent, std::optional<U64> reversal_of = std::nullopt,
               std::optional<RebaseWitness> rebase=std::nullopt,std::optional<NativeEvidence> native=std::nullopt,
               std::map<Path,AdoptedBefore> adopted={},std::optional<HostRequest> host=std::nullopt,const std::function<bool()>& guard={}) {
        require(adopted.empty()||(intent==Intent::Typed&&action=="operation"&&!reversal_of&&!rebase&&!native),"existing baseline only for explicit typed operation");
        std::set<Path> touched;for(const auto& d:changes)touched.insert(d.path);
        if (recovery_required_ || !validate(changes,adopted) || (rebase&&!rebase_checks(*rebase)) || (native&&!native_heads_current())||!host_dependency_current(host,touched)||(guard&&!guard())) { event(id, actor, action, "conflict", reversal_of,std::nullopt,host); return false; }
        if(native) {
            require(intent==Intent::ExecNet&&action=="operation"&&!rebase&&!reversal_of,"native evidence attached to wrong action");
            verify_native_evidence(*native,changes);require(native_scope_current(*native),"native selected scope does not bind current heads");
        }
        U64 staged_bytes=0;
        for(const auto& d:changes)if(d.after) {
            auto bytes=versions_.describe(*d.after).size;
            if(bytes>std::numeric_limits<U64>::max()-staged_bytes){event(id,actor,action,"storage_blocked",reversal_of,std::nullopt,host);return false;}
            staged_bytes+=bytes;
        }
        try{versions_.check_stage(stage_root(),staged_bytes);}
        catch(const StorageDenied&){event(id,actor,action,"storage_blocked",reversal_of,std::nullopt,host);return false;}
        Publication p{id,generation_,intent,std::string(actor),std::string(action),reversal_of,{},std::move(rebase),std::move(native),std::move(adopted),host};
        auto discard=[&] {
            for(const auto& r:p.receipts) if(r.delta.after) {
                auto f=stage_root().open(r.staging);
                if(f && stamp(*f)==r.move_stamp) stage_root().erase(r.staging);
            }
        };
        try {
            for(const auto& d:changes) {
                auto temporary=stage_name(d.path);
                auto before_stamp=current(d.path);
                require(d.before.has_value()==before_stamp.has_value(),"before image disappeared");
                if(auto proof=p.adopted.find(d.path);proof!=p.adopted.end())
                    require(before_stamp==proof->second.head.live,"reviewed existing source stamp changed");
                if(d.after) {
                    versions_.materialize(*d.after,stage_root(),temporary);
                    auto f=stage_root().open(temporary);
                    require(f.has_value(),"stage vanished");
                    p.receipts.push_back({d,before_stamp,temporary,stamp(*f)});
                } else {
                    require(before_stamp.has_value(),"empty deletion");
                    p.receipts.push_back({d,before_stamp,temporary,*before_stamp});
                }
            }
            if(!validate(changes,p.adopted)||(p.rebase&&!rebase_checks(*p.rebase))||(p.native&&!native_heads_current())||!host_dependency_current(host,touched)||(guard&&!guard())) { discard(); event(id,actor,action,"conflict",reversal_of,std::nullopt,host);return false; }
        } catch(...) {
            discard(); event(id,actor,action,"prepare_failed",reversal_of,std::nullopt,host); throw;
        }
        recovery_required_=true;
        put_prepared(p);
        prepared_=std::move(p);
        ensure_fault(Fault::AfterPrepare);
        return finish_prepared(guard);
    }
    void write_init() {
        if(!journal_) return;
        Wire w;w.put(static_cast<U64>(Record::Init));
        for(const auto& identity:{live_.identity(),views_.identity(),journal_->storage().identity()}) {
            w.put(identity.first);w.put(identity.second);
        }
        w.put(heads_.size());
        for(const auto& [path,head]:heads_) {
            w.str(path);put_ref(w,head.version,versions_);put_optional_stamp(w,head.live);
        }
        append_projected_frame(std::move(w));finish_timeline_projection();
    }
    void replay() {
        timeline_replaying_=true;
        auto frames=journal_->load();
        bool initialized=false;U64 prefix=0;
        for(auto& w:frames) {
            const auto prefix_before=prefix;prefix+=24+w.bytes.size();const auto frame_digest=sha256_bytes(w.bytes);
            auto host=unwrap_host(w);auto record=static_cast<Record>(w.get());
            require(initialized || record==Record::Init,"journal lacks initial state");
            if(record==Record::Init) {
                require(!initialized,"duplicate initial record");
                for(const auto& identity:{live_.identity(),views_.identity(),journal_->storage().identity()}) {
                    auto dev=w.get(),ino=w.get();
                    require(dev==identity.first && ino==identity.second,"journal root identity changed");
                }
                auto count=w.get();require(count>0 && count<=4096,"initial path count");
                for(U64 i=0;i<count;++i) {
                    auto path=w.path();auto id=get_ref(w,versions_);auto live=get_optional_stamp(w);
                    require(id && live && heads_.emplace(path,Head{id,live}).second,"invalid initial head");
                }
                initialized=true;
            } else if(record==Record::Prepared||record==Record::PreparedRebase||record==Record::PreparedNative||record==Record::PreparedExisting) {
                require(!prepared_,"overlapping publication intents");
                Publication p{};p.host=host;p.prepared_digest=frame_digest;p.operation=w.get();p.base=w.get();auto mode=w.get();
                require(mode<=static_cast<U64>(Intent::ExecNet),"invalid journal intent");
                p.intent=static_cast<Intent>(mode);p.actor=w.str();p.action=w.str();p.reversal_of=get_id(w);
                auto at=w.get(),count=w.get();
                require(p.operation>next_operation_ && p.base==generation_ && count>0 && count<=4096,
                        "invalid prepared generation/sequence");
                std::set<Path> paths, stages;std::map<Path,Head> newly_reviewed;
                for(U64 i=0;i<count;++i) {
                    auto path=w.path();auto before=get_ref(w,versions_),after=get_ref(w,versions_);
                    auto before_stamp=get_optional_stamp(w);auto stage=w.path();auto move_stamp=get_stamp(w);
                    auto known=heads_.contains(path)?heads_.at(path):Head{};
                    const bool adopt=record==Record::PreparedExisting&&!heads_.contains(path)&&before&&before_stamp;
                    if(adopt)newly_reviewed.emplace(path,Head{before,before_stamp,p.base});
                    require(paths.insert(path).second && stages.insert(stage).second
                            && stage.starts_with("stage-") && stage.find('/')==Path::npos
                            && (adopt||(before==known.version&&before_stamp==known.live))&&before!=after,
                            "prepared identity mismatch");
                    U64 number{};auto suffix=std::string_view(stage).substr(6);
                    auto parsed=std::from_chars(suffix.data(),suffix.data()+suffix.size(),number);
                    require(parsed.ec==std::errc{}&&parsed.ptr==suffix.data()+suffix.size()&&number>0
                        &&std::to_string(number)==suffix,"invalid durable staging ID");
                    next_stage_=std::max(next_stage_,number);
                    p.receipts.push_back({{path,before,after},before_stamp,stage,move_stamp});
                }
                if(record==Record::PreparedRebase) {
                    RebaseWitness witness;witness.original_base=w.get();auto n=w.get();
                    require(p.intent==Intent::Typed&&p.action=="operation"&&!p.reversal_of
                        &&witness.original_base<p.base&&n>0&&n<=4096,"invalid rebase witness");
                    for(U64 i=0;i<n;++i) {
                        auto path=w.path();auto version=get_ref(w,versions_);auto live=get_optional_stamp(w);auto revision=w.get();
                        Head head{version,live,revision};
                        require(revision<=witness.original_base&&known_head(path)==head
                            &&witness.dependencies.emplace(path,head).second,"rebase durable dependency mismatch");
                    }
                    for(const auto& r:p.receipts) require(witness.dependencies.contains(r.delta.path),"unwitnessed rebased write");
                    p.rebase=std::move(witness);
                }
                if(record==Record::PreparedNative) {
                    require(p.intent==Intent::ExecNet&&p.action=="operation"&&!p.reversal_of,"native journal action");
                    p.native=get_native(w);verify_native_evidence(*p.native,deltas(p));
                    require(native_scope_current(*p.native),"native scope replay mismatch");
                }
                if(record==Record::PreparedExisting){
                    require(p.intent==Intent::Typed&&p.action=="operation"&&!p.reversal_of&&!p.native&&!p.rebase&&!newly_reviewed.empty(),
                        "invalid existing baseline scope");
                    auto count=w.get();require(count==newly_reviewed.size(),"existing baseline receipt count");
                    for(U64 i=0;i<count;++i){auto path=w.path();auto digest=w.str();auto it=newly_reviewed.find(path);
                        require(it!=newly_reviewed.end()&&hash_shape(digest)&&it->second.version
                            &&sha256_fd(versions_.open_verified(*it->second.version))==digest
                            &&p.adopted.emplace(path,AdoptedBefore{it->second,digest}).second,"existing before-image proof mismatch");}
                }
                if(p.action=="operation") require(!p.reversal_of,"unexpected reversal");
                else {
                    require((p.action=="undo" || p.action=="redo") && p.reversal_of && originals_.contains(*p.reversal_of),
                            "unknown reversal");
                    const bool host_origin=std::any_of(host_requests_.begin(),host_requests_.end(),[&](const auto& entry){return entry.second.operation==*p.reversal_of;});
                    require(host_origin==host.has_value(),"unbound reversal of host operation or foreign host original");
                    auto& o=originals_.at(*p.reversal_of);
                    require(p.intent==o.intent && (p.action=="undo"?!o.undone:o.undone),
                            "invalid original state");
                    if(p.action=="undo"){
                        require(o.intent!=Intent::ExecNet||generation_==o.committed_generation,"replayed unsafe exec undo");
                        for(const auto& d:o.changes)require(known_head(d.path).revision==o.committed_generation,
                            "replayed undo superseded path");
                    }else require(o.undo_generation==generation_,"replayed stale redo");
                    auto expected=o.changes;
                    if(p.action=="undo") for(auto& d:expected) std::swap(d.before,d.after);
                    auto actual=deltas(p);
                    require(expected.size()==actual.size(),"reversal size mismatch");
                    for(std::size_t i=0;i<expected.size();++i)
                        require(expected[i].path==actual[i].path && expected[i].before==actual[i].before
                            && expected[i].after==actual[i].after,"reversal delta mismatch");
                }
                if(host){host_scope(*host);require(p.intent==Intent::Typed&&!p.rebase&&!p.native&&p.reversal_of.value_or(0)==host_original(*host)&&p.action==host_action(*host)&&p.actor==host->actor&&
                    !host->checkpoint&&host->review_digest==host_review_digest(*host,deltas(p),p.adopted),"host prepared review mismatch");
                    if(host->reversal){auto expected=host_reversal_changes(*host,false);require(p.adopted.empty()&&expected.size()==p.receipts.size(),"host reversal replay shape");
                        for(std::size_t i=0;i<expected.size();++i){const auto& d=p.receipts[i].delta;require(d.path==expected[i].path&&d.before==expected[i].before&&d.after==expected[i].after,"host reversal replay delta mismatch");}}
                    project_host_operation(*host,p.operation,p.base,"prepared");remember_host_changes(p);}
                next_operation_=p.operation;
                memory_event(p.operation,p.base,p.actor,p.action,"prepared",p.reversal_of,at,original_base_of(p),p.native);
                prepared_=std::move(p);
            } else if(record==Record::Committed||record==Record::CommittedWithStaging) {
                auto id=w.get(),generation=w.get(),at=w.get(),count=w.get();
                require(prepared_ && id==prepared_->operation && generation==generation_+1
                    && count==prepared_->receipts.size(),"terminal record mismatch");
                auto& p=*prepared_;require(host==p.host,"terminal host request mismatch");
                std::set<Path> seen;
                for(U64 i=0;i<count;++i) {
                    auto path=w.path(); auto after=get_id(w);auto st=get_optional_stamp(w);
                    auto found=std::find_if(p.receipts.begin(),p.receipts.end(),
                        [&](const PathReceipt& r){return r.delta.path==path;});
                    require(found!=p.receipts.end() && seen.insert(path).second && found->delta.after==after
                        && after.has_value()==st.has_value(),"terminal path mismatch");
                    if(st) require(same_renamed_inode(found->move_stamp,*st),"terminal inode mismatch");
                    heads_[path]={after,st,generation};
                }
                generation_=generation;advance_original(p);remember_host_dependency_terminal(p);
                if(host)project_host_operation(*host,id,generation_,"committed");
                if(record==Record::CommittedWithStaging){
                    auto n=w.get();std::set<Path> stages;
                    auto deletes=std::count_if(p.receipts.begin(),p.receipts.end(),[](const PathReceipt& r){return !r.delta.after;});
                    require(n>0&&n==static_cast<U64>(deletes),"terminal stage receipt count");
                    for(U64 i=0;i<n;++i){
                        auto path=w.path();auto st=get_stamp(w);
                        auto r=std::find_if(p.receipts.begin(),p.receipts.end(),[&](const PathReceipt& x){return !x.delta.after&&x.staging==path;});
                        require(r!=p.receipts.end()&&stages.insert(path).second&&same_renamed_inode(r->move_stamp,st),
                                "terminal cleanup receipt mismatch");
                        committed_stage_receipts_.push_back({*r,st});
                    }
                } // legacy terminal has no exact after-stage stamp, retain orphan conservatively
                memory_event(p.operation,generation_,p.actor,p.action,"committed",p.reversal_of,at,original_base_of(p),p.native);
                prepared_.reset();
            } else if(record==Record::RecoveryAdmission) {
                require(!host&&prepared_,"orphan owner recovery admission");auto a=get_recovery(w);auto at=w.get();
                verify_recovery(a,*prepared_,prefix_before);memory_event(a.operation,a.base,a.owner.actor,"recover_continue","recovery_admitted",std::nullopt,at);remember_recovery_event_owner(a);recovery_admissions_.push_back(std::move(a));
            } else if(record==Record::SimpleEvent||record==Record::NativeCheckpoint) {
                auto id=w.get(),generation=w.get();auto actor=w.str(),action=w.str(),state=w.str();
                auto reversal=get_id(w);auto at=w.get();
                require(generation==generation_ && id>0 && (id>next_operation_
                    || (prepared_ && id==prepared_->operation && state=="recovery_required")),
                    "invalid event sequence");
                next_operation_=std::max(next_operation_,id);
                std::optional<NativeEvidence> native;
                if(record==Record::NativeCheckpoint) {
                    require(action=="checkpoint"&&state=="conversation_only"&&!reversal,"native checkpoint state");
                    native=get_native(w);verify_native_evidence(*native,{});require(native_scope_current(*native),"native checkpoint scope mismatch");
                }
                if(prepared_&&id==prepared_->operation)require(host==prepared_->host,"pending host recovery event mismatch");
                if(host){host_scope(*host);require(!native&&reversal.value_or(0)==host_original(*host)&&actor==host->actor&&action==host_action(*host),"host event mismatch");
                    if(host->checkpoint)require((state=="conversation_only"||(host->no_effect&&state=="conflict"))&&host->review_digest==host_review_digest(*host,{},{}),"host checkpoint digest mismatch");
                    project_host_operation(*host,id,generation_,state);}
                memory_event(id,generation,actor,action,state,reversal,at,std::nullopt,std::move(native));
            } else throw std::runtime_error("unknown journal record");
            w.end();
        }
        require(initialized,"empty journal");
        recovery_required_=prepared_.has_value();timeline_replaying_=false;
        timeline_projection_pending_=false;timeline_projection_faulted_=false;timeline_projected_bytes_=journal_->size();
    }
public:
    Engine(Root live, Root views, Root versions, Copier& copier, const std::vector<Path>& initial,
            std::optional<Root> durable_root=std::nullopt, bool reopen_journal=false,
            JournalKind journal_kind=JournalKind::Binary,StoragePolicy storage_policy={})
        : live_(std::move(live)), views_(std::move(views)),
          versions_(std::move(versions), copier,storage_policy), copy_(copier) {
        if(durable_root) journal_=make_journal(std::move(*durable_root),reopen_journal,journal_kind);
        if(reopen_journal) {
            require(journal_ && initial.empty(),"restart must use durable recorded initial state");
            replay();return;
        }
        for (const auto& path : initial) {
            auto f = live_.open(path);
            require(f.has_value(), "initial protected file missing");
            auto id=versions_.capture(*f);versions_.retain(id);
            heads_[path] = Head{id, stamp(*f)};
        }
        write_init();
    }
    void fixture_interrupt_timeline_terminal_projection(){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!prepared_&&!fixture_interrupt_timeline_terminal_,"timeline terminal fixture unavailable");
        fixture_interrupt_timeline_terminal_=true;
    }
    void fixture_fault(Fault f) {
        require(journal_!=nullptr,"fault requires durable journal");
        if(f==Fault::BeforeSqliteCommit) journal_->fixture_abort_next_append();
        else fault_=f;
    }
#ifdef WTE_WITH_SQLITE
    SqlState fixture_index_head(){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_,"index cache unavailable");return sql->fixture_index_head();
    }
    DerivedStoreStats fixture_publish_index_pages(const SqlState& expected,bool fault=false){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_&&expected.generation==generation_,"index cache scope refused");
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"index cache physical source drift");
        return sql->fixture_publish_index_pages(expected,heads_,fault);
    }
    DerivedRootWitness fixture_index_root_witness(){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_,"derived owner unavailable");
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"derived physical source changed");
        return sql->fixture_index_root_witness(heads_);
    }
    void fixture_pin_index_root(const SqlState& expected,const DerivedPinInventory& inventory,const DerivedPin& pin){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_&&generation_==expected.generation,"derived owner unavailable");
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"derived physical source changed");
        sql->fixture_pin_index_root(expected,inventory,pin,heads_);
    }
    void fixture_release_index_pin(const SqlState& expected,const DerivedPinInventory& inventory,const DerivedPin& pin,bool exact_host_release){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_&&generation_==expected.generation,"derived owner unavailable");
        sql->fixture_release_index_pin(expected,inventory,pin,exact_host_release);
    }
    DerivedGcStats fixture_collect_index_pages(const SqlState& expected,const DerivedPinInventory& inventory,const std::vector<DerivedRootWitness>& roots,const std::set<U64>& retire,bool fault=false){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());require(sql&&!needs_recovery()&&!prepared_&&generation_==expected.generation,"derived owner unavailable");
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"derived physical source changed");
        return sql->fixture_collect_index_pages(expected,heads_,inventory,roots,retire,fault);
    }
    bool fixture_verified_index_pages(){
        auto* sql=dynamic_cast<SqliteJournal*>(journal_.get());if(!sql||needs_recovery()||prepared_)return false;
        for(const auto& [path,head]:heads_)if(!stamp_still(path,head))return false;
        return sql->fixture_verified_index_pages(heads_);
    }
#endif
    bool needs_recovery() const { return recovery_required_; }
    // Compatibility ONLY for the older isolated synthetic non-host tests.
    // A host-bound PREPARED can NEVER continue via this unguarded entry.
    bool recover_pending() {
        require(journal_&&prepared_&&recovery_required_&&!prepared_->host,"legacy fixture recovery is not a host owner approval");
        return finish_prepared();
    }
    class ReviewedHostRecovery {
        friend class Engine;
        const Engine* engine_{};RecoveryAdmission review_;
        ReviewedHostRecovery(const Engine& e,RecoveryAdmission a):engine_(&e),review_(std::move(a)){}
    public:
        ReviewedHostRecovery(const ReviewedHostRecovery&)=delete;ReviewedHostRecovery& operator=(const ReviewedHostRecovery&)=delete;
        ReviewedHostRecovery(ReviewedHostRecovery&& o)noexcept:engine_(std::exchange(o.engine_,nullptr)),review_(std::move(o.review_)){}
        const RecoveryAdmission& preview()const{require(engine_,"consumed recovery review");return review_;}
    };
    struct RecoveryResult {host::Outcome outcome;std::optional<HostIndexEntry> authority;};
    ReviewedHostRecovery fixture_review_host_recovery(const host::Binding& current_scope,const host::Id& request,U64 operation,const host::Guard& guard){
        require(journal_&&journal_->unchanged()&&recovery_required_&&prepared_&&prepared_->host&&
            prepared_->operation==operation&&prepared_->host->request_id==host_hex(request)&&guard(),"pending host recovery unavailable");
        auto owner=recovery_owner(current_scope);auto& p=*prepared_;recovery_owner_scope(p,owner);
        require(next_recovery_review_<std::numeric_limits<U64>::max(),"recovery review counter exhausted");RecoveryAdmission a;
        a.operation=p.operation;a.base=generation_;a.prefix_bytes=journal_->size();a.request_id=p.host->request_id;a.prepared_digest=p.prepared_digest;a.head_digest=typed_view_base_digest(heads_,generation_);
        a.owner=std::move(owner);a.observations=observe_recovery(p);Wire nonce;nonce.str("wte:fixture:recovery-review:v1");nonce.str(a.owner.lease);nonce.put(a.owner.writer_epoch);nonce.str(a.prepared_digest);nonce.put(a.prefix_bytes);nonce.put(++next_recovery_review_);
        a.review_id=sha256_bytes(nonce.bytes).substr(0,32);a.review_digest=recovery_review_digest(a);verify_recovery(a,p,journal_->size());
        require(guard()&&recovery_positions_current(p,a.observations),"recovery preview became stale");return ReviewedHostRecovery(*this,std::move(a));
    }
    RecoveryResult fixture_approve_host_recovery(ReviewedHostRecovery&& review,const host::Approval& approval,const host::Binding& current_scope,const host::Guard& guard,const std::function<U64()>& clock){
        require(std::exchange(review.engine_,nullptr)==this,"foreign or consumed owner recovery review");auto a=std::move(review.review_);
        auto authorized=[&]{try{return approval.allowed&&approval.binding==current_scope&&recovery_owner(current_scope)==a.owner&&
            approval.request_id==host_unhex<16>(a.request_id)&&approval.review_id==host_unhex<16>(a.review_id)&&approval.exact_review_digest==host_unhex<32>(a.review_digest)&&guard()&&clock()<approval.deadline_tick;}
            catch(const std::exception&){return false;}};
        if(!authorized())return {host::Outcome::Denied,{}};
        if(!journal_||!journal_->unchanged()||!prepared_||!recovery_required_||a.prefix_bytes!=journal_->size())return {host::Outcome::Conflict,{}};
        try{verify_recovery(a,*prepared_,journal_->size());}
        catch(const std::exception&){return {host::Outcome::Conflict,{}};}
        if(!authorized())return {host::Outcome::Denied,{}};
        if(!recovery_positions_current(*prepared_,a.observations))return {host::Outcome::Conflict,{}};
        // Admission must itself be durable before moving another file. A
        // crash here cannot create a standing grant: reopen requires a new
        // fresh owner review, and only the original receipt can become terminal.
        try{
            Wire w;w.put(static_cast<U64>(Record::RecoveryAdmission));put_recovery(w,a);auto at=now_ms();w.put(at);append_projected_frame(std::move(w));
            recovery_admissions_.push_back(a);memory_event(a.operation,a.base,a.owner.actor,"recover_continue","recovery_admitted",std::nullopt,at);remember_recovery_event_owner(a);finish_timeline_projection();
            auto done=finish_prepared(authorized,&a);auto row=host_requests_.at(a.request_id);
            return {done?host::Outcome::Committed:host::Outcome::RecoveryRequired,std::move(row)};
        }catch(...){recovery_required_=true;return {host::Outcome::TransportUnknown,{}};}
    }
    const std::vector<RecoveryAdmission>& fixture_recovery_admissions()const{return recovery_admissions_;}
    U64 journal_bytes() const { return journal_ ? journal_->size() : 0; }
    U64 journal_file_bytes() const { return journal_ ? journal_->file_bytes() : 0; }
    const Root& live() const { return live_; }
    U64 generation() const { return generation_; }
    std::optional<U64> operation_origin(U64 id)const{return originals_.at(id).merged_from_base;}
    const std::optional<NativeEvidence>& operation_effects(U64 id)const{return originals_.at(id).native;}
    StorageStats storage_stats()const{return versions_.stats();}
    U64 storage_available()const{return versions_.available();}
    void fixture_storage_policy(StoragePolicy policy){require(!needs_recovery(),"cannot change storage while recovering");versions_.set_policy(policy);}
    void fixture_change_draft_stamp(VersionId id){versions_.fixture_change_draft_stamp(id);}
    GcReport collect_unreferenced() {
        require(!prepared_&&!recovery_required_,"GC prohibited during unresolved publication");
        auto guard=[&]{return !journal_||journal_->unchanged();};
        require(guard(),"GC denied: journal freshness lost");
        auto report=versions_.collect_unreferenced_drafts(guard);
        if(journal_)for(const auto& terminal:committed_stage_receipts_) {
            const auto& r=terminal.original;
            // Only a known terminal receipt in journal-private staging;
            // never enumerate/delete live workspace, views or output files.
            require(guard(),"journal changed before stage GC");
            try{
                auto f=stage_root().open(r.staging);
                if(!f)continue;
                if(stamp(*f)!=terminal.terminal_stamp||!versions_.equal(r.delta.before,f)){
                    ++report.changed;continue;
                }
                auto bytes=metadata(*f).size;
                require(guard(),"journal changed before stage GC");
                stage_root().erase(r.staging);++report.stage_files;report.stage_bytes+=bytes;
            }catch(const std::exception&){++report.changed;}
        }
        return report;
    }
    U64 version_count() const { return versions_.count(); }
    U64 history_bytes() const { return versions_.bytes(); }
    const std::vector<Event>& events() const { return events_; }
    const ViewStats& view_stats() const { return view_stats_; }
    View begin(Intent intent) {
        require(!recovery_required_, "recovery required");
        for (const auto& [path, head] : heads_) {
            ++view_stats_.baseline_checks;
            require(stamp_still(path, head), "protected base changed externally");
        }
        Path name; do { name="view-"+std::to_string(++next_view_); } while(views_.child_exists(name));
        auto tree = views_.child(name);
        ++view_stats_.opens;
        return View(std::move(tree), name, versions_, view_stats_, generation_, intent, heads_);
    }
    SavedView save(View&& view) {
        require(view.versions_ == &versions_ && !view.frozen_ && view.base == generation_ && !recovery_required_,
                "checkpoint base no longer current");
        SavedView saved{view.directory_, view.upper_.identity(), view.base, view.next_blob_,
                        view.intent, view.expected, view.overlay_,view.dependencies_,view.protected_rename_targets_, {}, {}};
        // Canonical bytes written to the private view. No model-supplied
        // filenames or parser. The in-process trusted receipt holds the
        // exact descriptor and stamps; writing it does not commit deltas.
        std::ostringstream manifest;
        manifest << "wte-view-v1 " << saved.base << ' ' << saved.next_blob << ' '
                 << static_cast<int>(saved.intent) << '\n';
        auto emit_stamp = [&](const Stamp& value) {
            manifest << ' ' << value.dev << ' ' << value.ino << ' ' << value.mode << ' ' << value.size
                     << ' ' << value.modified.tv_sec << ' ' << value.modified.tv_nsec
                     << ' ' << value.changed.tv_sec << ' ' << value.changed.tv_nsec;
        };
        for (const auto& [path, head] : saved.expected) {
            require(stamp_still(path, head), "checkpoint observed external mutation");
            manifest << "base " << path << ' ' << head.version.value_or(0) << ' ' << head.revision;
            if (head.live) emit_stamp(*head.live);
            manifest << '\n';
        }
        for (const auto& [path, slot] : saved.overlay) {
            manifest << "overlay " << path << ' ' << static_cast<int>(slot.kind) << ' ' << slot.version;
            if (slot.kind == Slot::Kind::Upper) {
                auto fd = view.upper_file(slot);
                auto value = stamp(fd);
                saved.upper_stamps.emplace(slot.blob, value);
                manifest << ' ' << slot.blob;
                emit_stamp(value);
            } else if (slot.kind == Slot::Kind::Lower) {
                static_cast<void>(versions_.open_verified(slot.version));
            }
            manifest << '\n';
        }
        for(const auto& path:saved.dependencies)manifest<<"dependency "<<path<<'\n';
        for(const auto& path:saved.protected_rename_targets)manifest<<"protected-rename "<<path<<'\n';
        saved.manifest = manifest.str();
        write_new(view.upper_, "checkpoint", saved.manifest);
        // Move the root FD out of the caller; the caller cannot continue
        // changing a saved view. A reopen creates a new checked FD.
        Root closed = std::move(view.upper_);
        static_cast<void>(closed);
        view.versions_ = nullptr;
        return saved;
    }
    View reopen(SavedView&& saved) {
        require(!recovery_required_ && saved.base == generation_, "stale saved view generation");
        auto tree = views_.reopen_child(saved.directory);
        require(tree.identity() == saved.root_identity
            && read_text(tree, "checkpoint") == saved.manifest, "saved view identity/manifest changed");
        for (const auto& [path, head] : saved.expected)
            require(stamp_still(path, head), "saved view lower changed");
        for (const auto& [blob, value] : saved.upper_stamps) {
            auto fd = tree.open(blob);
            require(fd && stamp(*fd) == value, "saved upper changed");
        }
        for (const auto& [path, slot] : saved.overlay) {
            static_cast<void>(path);
            if (slot.kind == Slot::Kind::Lower)
                static_cast<void>(versions_.open_verified(slot.version));
        }
        tree.erase("checkpoint"); // consume the checkpoint only after validation
        View result(std::move(tree), saved.directory, versions_, view_stats_, saved.base,
                    saved.intent, std::move(saved.expected));
        result.overlay_ = std::move(saved.overlay);
        result.dependencies_=std::move(saved.dependencies);
        result.protected_rename_targets_=std::move(saved.protected_rename_targets);
        result.next_blob_ = saved.next_blob;
        return result;
    }
    void fixture_corrupt_saved_upper(const SavedView& saved) {
        auto tree = views_.reopen_child(saved.directory);
        require(tree.identity() == saved.root_identity && !saved.upper_stamps.empty(),
                "test needs an own known saved upper");
        overwrite(tree, saved.upper_stamps.begin()->first, "simulated upper drift");
    }
private:
    Pending build_pending(View& view,const std::vector<Path>& explicit_creates,U64 effective_base,
                          const std::set<Path>& verified_native_moves={}) {
        require(view.versions_ == &versions_ && !view.frozen_, "inactive or unrelated view");
        require(explicit_creates.empty() || view.intent == Intent::Typed, "exec output cannot become typed create");
        require(verified_native_moves.empty()||view.intent==Intent::ExecNet,"native moves only in fixed fixture seal");
        Pending result{effective_base, view.intent, {}};
        if (effective_base != generation_ || recovery_required_) return result; // no stale post images
        // Inspect only dirty logical names. Retain known protected files
        // and explicitly typed creates; new ordinary outputs remain upper
        // data but are never captured by the reversible history.
        struct Candidate { Path path; VersionRef before, lower_after; std::optional<Fd> upper_after; };
        std::vector<Candidate> candidates;
        std::set<Path> explicit_names;
        for (const auto& path : explicit_creates) {
            auto old = view.expected.find(path);
            require(explicit_names.insert(path).second
                && (old == view.expected.end() || !old->second.version)
                && view.exists(path), "explicit create must be absent at base and present in upper");
        }
        for(const auto& path:view.protected_rename_targets_) if(view.exists(path))explicit_names.insert(path);
        for(const auto& path:verified_native_moves) {
            auto old=view.expected.find(path);
            require((old==view.expected.end()||!old->second.version)&&view.exists(path),"invalid native move target");
            explicit_names.insert(path);
        }
        for (const auto& [path, slot] : view.overlay_) {
            auto it = view.expected.find(path);
            VersionRef before = it == view.expected.end() ? std::nullopt : it->second.version;
            if (!before && !explicit_names.contains(path)) continue;
            if (slot.kind == Slot::Kind::Absent) {
                if (before) candidates.push_back({path,before,std::nullopt,std::nullopt});
            } else if (slot.kind == Slot::Kind::Lower) {
                auto after = versions_.open_verified(slot.version);
                bool same = before == slot.version;
                if (!same && before && versions_.describe(*before) == versions_.describe(slot.version)) {
                    auto prior = versions_.open_verified(*before);
                    same = bytes_equal(prior, after);
                }
                if (!same) candidates.push_back({path,before,slot.version,std::nullopt});
            } else {
                std::optional<Fd> now(view.upper_file(slot));
                if (!versions_.equal(before, now))
                    candidates.push_back({path,before,std::nullopt,std::move(now)});
            }
        }
        result.drafts=versions_.hold();
        for (const auto& c : candidates) {
            auto after=c.upper_after?VersionRef(versions_.capture(*c.upper_after)):c.lower_after;
            if(after)result.drafts->add(*after);
            result.changes.push_back({c.path,c.before,after});
        }
        return result;
    }
public:
    ExistingReview review_existing(const Path& path) const {
        require(!recovery_required_&&!heads_.contains(path),"existing path is already tracked or recovery required");
        auto f=live_.open(path);require(f.has_value(),"explicit existing target missing");
        auto expected=stamp(*f);auto digest=sha256_fd(*f);
        require(stamp(*f)==expected&&current(path)==expected,"existing review identity changed");
        return ExistingReview(this,generation_,path,expected,std::move(digest));
    }
    Pending prepare_existing(ExistingReview&& review,ExistingAction action,std::string_view data={},const Path& destination={}) {
        auto owner=std::exchange(review.owner,nullptr);
        require(owner==this&&review.base==generation_&&!recovery_required_&&!heads_.contains(review.path)&&hash_shape(review.sha256),"invalid/stale explicit existing review");
        auto f=live_.open(review.path);require(f&&stamp(*f)==review.expected&&sha256_fd(*f)==review.sha256
            &&current(review.path)==review.expected,"reviewed existing source changed");
        require(action!=ExistingAction::Replace||data.size()<=FILE_LIMIT,"replacement exceeds fixture bound");
        if(action==ExistingAction::Replace&&metadata(*f).size==data.size()&&sha256_bytes(data)==review.sha256){
            std::string before(data.size(),'\0');require(read_at(*f,before.data(),before.size(),0)==before.size()
                &&before==data&&current(review.path)==review.expected,"no-op exact source changed");
            Pending no_op{generation_,Intent::Typed,{}};
            no_op.no_effect=NoEffectWitness{review.path,Head{std::nullopt,review.expected,0},review.sha256};
            require(no_effect_current(*no_op.no_effect),"no-op source identity changed");return no_op; // no snapshots, no file effects
        }
        if(action==ExistingAction::Rename){
            require(review.path!=destination&&!destination.empty(),"invalid existing rename destination");
            // An untracked occupied destination requires its own explicit
            // reviewed before-image. This fixture does not guess/adopt it.
            require(heads_.contains(destination)||!live_.open(destination),"rename destination needs separate existing review");
        }
        auto view=begin(Intent::Typed);
        auto before=versions_.capture(*f);auto held=versions_.hold();held->add(before);
        require(stamp(*f)==review.expected&&current(review.path)==review.expected&&sha256_fd(versions_.open_verified(before))==review.sha256
            &&versions_.equal(before,f),"existing source changed during capture");
        Head witness{before,review.expected,generation_};
        view.expected.emplace(review.path,witness); // private draft baseline only
        switch(action){
            case ExistingAction::Delete:view.erase(review.path);break;
            case ExistingAction::Replace:view.replace(review.path,data);break;
            case ExistingAction::Rename:view.rename(review.path,destination);break;
        }
        auto pending=build_pending(view,{},generation_);
        require(!pending.changes.empty()&&pending.drafts,"explicit mutation yielded no ordinary file effect");
        pending.drafts->add(before);pending.adopted.emplace(review.path,AdoptedBefore{witness,review.sha256});
        return pending;
    }
    Pending seal(View& view,const std::vector<Path>& explicit_creates={}) {
        return build_pending(view,explicit_creates,view.base);
    }
    std::optional<ReviewedRebase> review_rebase(View& view,std::string_view actor,const std::vector<Path>& explicit_creates={}) {
        require(view.versions_==&versions_&&!view.frozen_,"invalid view review");
        auto conflict=[&]() -> std::optional<ReviewedRebase> {
            view.frozen_=true;event(++next_operation_,actor,"rebase","conflict");return std::nullopt;
        };
        if(recovery_required_||view.intent!=Intent::Typed||view.base>=generation_)return conflict();
        // Typed trace includes every observed read/existence/metadata plus
        // both rename endpoints, and all writes even if later net no-op.
        auto paths=view.dependencies_;
        for(const auto& [path,slot]:view.overlay_){static_cast<void>(slot);paths.insert(path);}
        for(const auto& path:explicit_creates){static_cast<void>(components(path));paths.insert(path);}
        if(paths.empty()||paths.size()>4096)return conflict();
        RebaseWitness witness;witness.original_base=view.base;
        for(const auto& path:paths) {
            auto old=view.expected.find(path);
            witness.dependencies.emplace(path,old==view.expected.end()?Head{}:old->second);
        }
        if(!rebase_checks(witness))return conflict();
        std::optional<Pending> built;
        try{built=build_pending(view,explicit_creates,generation_);}
        catch(const std::exception&){return conflict();}
        auto pending=std::move(*built);
        if(pending.changes.empty())return conflict();
        if(!rebase_checks(witness))return conflict();
        for(const auto& d:pending.changes)require(witness.dependencies.contains(d.path),"unwitnessed reviewed change");
        view.frozen_=true;
        return ReviewedRebase(this,std::string(actor),std::move(pending),std::move(witness));
    }
    std::optional<U64> commit_rebase(ReviewedRebase&& review) {
        auto pins=std::move(review.pending_.drafts);
        U64 id=++next_operation_;
        auto owner=std::exchange(review.owner_,nullptr);
        if(owner!=this||review.pending_.base!=generation_||recovery_required_||!rebase_checks(review.witness_)) {
            event(id,review.actor_,"rebase","conflict");return std::nullopt;
        }
        if(!apply(id,review.pending_.changes,review.actor_,"operation",Intent::Typed,std::nullopt,
                  std::move(review.witness_)))return std::nullopt;
        return id;
    }
    std::optional<U64> commit(Pending&& p, std::string_view actor) {
        auto pins=std::move(p.drafts);
        U64 id = ++next_operation_;
        if (p.base != generation_ || recovery_required_) { event(id, actor, "operation", "conflict"); return std::nullopt; }
        if(p.native&&(!native_heads_current()||!native_scope_current(*p.native))){event(id,actor,"operation","conflict");return std::nullopt;}
        if (p.changes.empty()) {
            require(p.adopted.empty(),"no-op may not adopt a baseline");
            if(p.no_effect&&!no_effect_current(*p.no_effect)){event(id,actor,"checkpoint","conflict");return std::nullopt;}
            if(p.native){require(p.intent==Intent::ExecNet,"invalid native checkpoint");verify_native_evidence(*p.native,{});}
            event(id, actor, "checkpoint", "conversation_only",std::nullopt,std::move(p.native)); return std::nullopt;
        }
        if (!apply(id, p.changes, actor, "operation",p.intent,std::nullopt,std::nullopt,std::move(p.native),std::move(p.adopted))) return std::nullopt;
        return id;
    }
    HostViewWitness fixture_pin_typed_view(const View& view,std::string id,const std::vector<Path>& selected,std::string compatibility){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!prepared_&&view.versions_==&versions_&&!view.frozen_&&view.intent==Intent::Typed&&
            view.base==generation_&&view.expected==heads_&&host_id(id)&&native_heads_current(),"typed view pin base unavailable");
        auto closure=host_selected_root(selected,compatibility,{}, {},false);
        Wire identity;identity.str("wte:typed-view:actual-root-id:v1");identity.str(id);auto root_id=view.upper_.identity();identity.put(root_id.first);identity.put(root_id.second);identity.str(view.directory_);identity.put(view.base);
        return {sha256_bytes(identity.bytes).substr(0,32),typed_view_base_digest(view.expected,view.base),std::move(compatibility),std::move(closure),{},selected};
    }
    struct SealedTypedView {Pending pending;HostViewWitness witness;std::optional<HostDependency> dependency;};
    SealedTypedView fixture_seal_typed_view(View& view,HostViewWitness witness,std::string after_compatibility){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!prepared_&&view.versions_==&versions_&&!view.frozen_&&view.intent==Intent::Typed&&
            view.base==generation_&&view.expected==heads_&&hash_shape(after_compatibility)&&native_heads_current()&&
            witness.base_digest==typed_view_base_digest(view.expected,view.base)&&witness.dependency_root==host_selected_root(witness.selected,witness.compatibility,{}, {},false),"typed view seal stale or mismatched");
        auto pending=seal(view);view.frozen_=true;require(pending.base==generation_&&pending.adopted.empty()&&validate(pending.changes,pending.adopted),"typed view exact seal unavailable");
        bool touched=false;auto before=host_selected_root(witness.selected,witness.compatibility,pending.changes,{},false,&touched);
        require(before==witness.dependency_root,"typed view dependency prior changed");std::optional<HostDependency> dep;
        if(touched){auto after=host_selected_root(witness.selected,after_compatibility,pending.changes,{},true);require(before!=after,"typed view dependency no-op transition");
            dep=HostDependency{witness.selected,witness.compatibility,std::move(after_compatibility),std::move(before),std::move(after)};}
        else require(after_compatibility==witness.compatibility,"compatibility-only transition unsupported");
        witness.sealed_effect=typed_view_seal_digest(witness,pending.changes,dep,generation_);
        return {std::move(pending),std::move(witness),std::move(dep)};
    }
    Pending fixture_prepare_typed_driver(const host::TypedFile& mutation,std::string_view bytes){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!prepared_&&host::relative_shape(mutation.relative_path),"typed driver workspace unavailable");
        const auto& path=mutation.relative_path;static_cast<void>(components(path));auto current_file=live_.open(path);
        if(mutation.after)require(bytes.size()==mutation.after->bytes&&host_unhex<32>(sha256_bytes(bytes))==mutation.after->sha256,"typed stage bytes differ");
        else require(bytes.empty(),"typed delete carries data");
        if(mutation.action==host::TypedAction::Create){
            require(!mutation.expected_before&&mutation.after&&!current_file&&!known_head(path).version,"typed create target not missing");
            auto view=begin(Intent::Typed);view.create(path,bytes);return seal(view,{path});
        }
        require((mutation.action==host::TypedAction::Delete||mutation.action==host::TypedAction::Replace)&&mutation.expected_before&&current_file&&
            host_unhex<32>(sha256_fd(*current_file))==*mutation.expected_before,"typed driver exact existing digest differs");
        require(mutation.after.has_value()==(mutation.action==host::TypedAction::Replace),"typed driver data shape differs");
        if(!heads_.contains(path)){
            auto review=review_existing(path);require(host_unhex<32>(review.sha256)==*mutation.expected_before,"typed existing review drift");
            return prepare_existing(std::move(review),mutation.action==host::TypedAction::Replace?ExistingAction::Replace:ExistingAction::Delete,bytes);
        }
        const auto prior=known_head(path);
        require(prior.version&&stamp_still(path,prior)&&versions_.equal(prior.version,current_file),"typed known prior differs");
        // Plain Replace has no metadata request. Avoid physically rewriting
        // identical bytes just to manufacture a new mtime/version.
        if(mutation.action==host::TypedAction::Replace&&mutation.after->sha256==*mutation.expected_before){
            Pending no_op{generation_,Intent::Typed,{}};no_op.no_effect=NoEffectWitness{path,prior,host_hex(*mutation.expected_before)};
            require(no_effect_current(*no_op.no_effect),"tracked no-op source identity changed");return no_op;
        }
        auto view=begin(Intent::Typed);if(mutation.action==host::TypedAction::Replace)view.replace(path,bytes);else view.erase(path);auto p=seal(view);
        require(!p.changes.empty(),"explicit typed mutation lost exact effect witness");return p;
    }
    std::vector<host::Change> fixture_typed_driver_preview(const HostRequest& h,const Pending& p){
        require(h.review_digest==host_review_digest(h,p.changes,p.adopted),"typed driver preview digest mismatch");return typed_change_projection(h,p.changes,p.adopted);
    }
    std::vector<host::Change> fixture_typed_driver_reversal_preview(const HostRequest& h){
        auto changes=host_reversal_changes(h,true);require(h.review_digest==host_review_digest(h,changes,{}),"reversal driver preview digest mismatch");return typed_change_projection(h,changes,{});
    }
    std::vector<host::Change> fixture_typed_driver_history(const HostIndexEntry& inspected,const std::function<bool()>& guard)const{
        static_cast<void>(fixture_host_committed_changes(inspected,guard));return host_change_projection_.at(inspected.request.request_id);
    }
    HostRequest fixture_review_host_request(HostRequest host,const Pending& p){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!host.reversal&&p.intent==Intent::Typed&&!p.native&&p.base==generation_&&host.base==p.base,"host review unavailable");
        host.checkpoint=p.changes.empty();
        require(!host.no_effect||host.no_effect==p.no_effect,"foreign no-effect witness");host.no_effect=p.no_effect;
        validate_host(host,false);require(validate(p.changes,p.adopted)&&(!host.no_effect||no_effect_current(*host.no_effect)),"host review before images changed");
        if(host.dependency){auto roots=host_dependency_roots(*host.dependency,p.changes,p.adopted);host.dependency->root_before=roots.first;host.dependency->root_after=roots.second;}
        host.review_digest=host_review_digest(host,p.changes,p.adopted);host_scope(host);return host;
    }
    std::optional<HostIndexEntry> fixture_inspect_host(std::string_view workspace,std::string_view kind,std::string_view subject,std::string_view request,const std::function<bool()>& guard)const{
        require(journal_&&journal_->unchanged()&&guard()&&host_id(workspace)&&host_id(subject)&&host_id(request)&&(kind=="study"||kind=="chat"),"host inspection unavailable");
        if(!host_requests_.empty()){const auto& origin=host_requests_.begin()->second.request;require(origin.workspace==workspace&&origin.subject_kind==kind&&origin.subject==subject,"foreign host inspection scope");}
        auto found=host_requests_.find(std::string(request));if(found==host_requests_.end())return {};
        const auto& h=found->second.request;require(h.workspace==workspace&&h.subject_kind==kind&&h.subject==subject&&guard(),"foreign host inspection scope");return found->second;
    }
    host::TimelinePage fixture_host_timeline(const host::Binding& current,const std::optional<host::TimelineCursor>& cursor,U64 limit,const host::Guard& guard)const{
        require(journal_&&journal_->unchanged()&&host::valid(current)&&limit>0&&limit<=host::TIMELINE_ROWS&&guard(),"host timeline unavailable");
        if(!host_requests_.empty())require(host::same_subject(host_origin_binding(host_requests_.begin()->second.request),current),"foreign host timeline scope");
        auto head=timeline_head(current);
        U64 total=host_requests_.empty()?0:static_cast<U64>(events_.size()),after=0;
        if(cursor){
            require(cursor->instance.lock()==timeline_instance_&&cursor->head==head&&cursor->after_event>0&&cursor->after_event<total,
                "expired or foreign host timeline cursor");after=cursor->after_event;
        }
        host::TimelinePage page{head,after,total,{},{}};
        page.rows.reserve(static_cast<std::size_t>(limit));
        // The existing replay vector is indexed directly; a separate
        // in-memory operation mapping is populated by those exact frames.
        // No per-page full journal/host index scan or unbounded path load.
        while(page.scanned_through<total&&page.scanned_through-after<host::TIMELINE_SCAN&&page.rows.size()<limit){
            const auto ordinal=++page.scanned_through;const auto& e=events_.at(static_cast<std::size_t>(ordinal-1));
            auto origin=host_operation_requests_.find(e.operation);
            if(origin==host_operation_requests_.end())continue; // unbound/legacy fixture events are not an authorized host row
            const auto& row=host_requests_.at(origin->second);
            page.rows.push_back(timeline_event(ordinal,e,row));
        }
        if(page.scanned_through<total)page.next=host::TimelineCursor{timeline_instance_,head,page.scanned_through};
        require(guard()&&journal_->unchanged()&&timeline_head(current)==head&&host::valid_timeline_page(page,current,cursor,limit),"host timeline changed or revoked");
        return page;
    }
    std::vector<Delta> fixture_host_committed_changes(const HostIndexEntry& inspected,const std::function<bool()>& guard)const{
        const auto& h=inspected.request;auto actual=fixture_inspect_host(h.workspace,h.subject_kind,h.subject,h.request_id,guard);
        require(actual&&*actual==inspected&&actual->state=="committed"&&guard(),"host operation is not verified committed");
        if(!h.reversal)return originals_.at(actual->operation).changes;
        const auto& original=host_original_entry(h);auto changes=originals_.at(original.operation).changes;
        if(h.reversal->direction=="undo")for(auto& d:changes)std::swap(d.before,d.after);
        return changes;
    }
    HostIndexEntry fixture_submit_host(const HostRequest& host,const std::function<Pending()>& produce,const std::function<bool()>& guard){
        require(journal_&&journal_->unchanged()&&!host.reversal&&guard(),"host submit unavailable");host_scope(host);
        auto found=host_requests_.find(host.request_id);
        if(found!=host_requests_.end()){require(found->second.request==host&&guard(),"host request id already bound to different review");return found->second;}
        require(!recovery_required_&&!prepared_&&journal_->unchanged()&&host.base==generation_&&guard(),"host submit needs current authority");
        auto p=produce();auto pins=std::move(p.drafts);
        require(p.intent==Intent::Typed&&!p.native&&p.base==host.base&&host.checkpoint==p.changes.empty()&&host.no_effect==p.no_effect&&
            host.review_digest==host_review_digest(host,p.changes,p.adopted)&&guard(),"host request differs from reviewed content");
        auto id=++next_operation_;
        if(p.changes.empty()){
            require(p.adopted.empty()&&!host.dependency&&host_dependency_current(host)&&guard(),"checkpoint cannot change dependency or files or use stale view");
            const bool intact=!host.no_effect||no_effect_current(*host.no_effect); // admit only this exact before image
            event(id,host.actor,"checkpoint",intact?"conversation_only":"conflict",std::nullopt,std::nullopt,host); // final recheck in event()
        }else static_cast<void>(apply(id,p.changes,host.actor,"operation",Intent::Typed,std::nullopt,std::nullopt,std::nullopt,std::move(p.adopted),host,guard));
        return host_requests_.at(host.request_id);
    }
    HostRequest fixture_review_host_reversal(HostRequest host){
        require(journal_&&journal_->unchanged()&&!recovery_required_&&!prepared_&&host.reversal&&!host.checkpoint&&host.base==generation_,"host reversal review unavailable");
        validate_host(host,false);auto expected=host_reversed_dependency(host);
        require(!host.dependency||host.dependency==expected,"host reversal dependency review differs");host.dependency=std::move(expected);
        auto changes=host_reversal_changes(host,true);
        host.review_digest=host_review_digest(host,changes,{});host_scope(host);return host;
    }
    HostIndexEntry fixture_submit_host_reversal(const HostRequest& host,const std::function<bool()>& guard){
        require(journal_&&journal_->unchanged()&&host.reversal&&guard(),"host reversal submit unavailable");host_scope(host);
        auto found=host_requests_.find(host.request_id);
        if(found!=host_requests_.end()){require(found->second.request==host&&guard(),"host reversal request already bound to different review");return found->second;}
        require(!recovery_required_&&!prepared_&&host.base==generation_&&guard(),"host reversal needs current authority");
        auto changes=host_reversal_changes(host,true);
        require(host.review_digest==host_review_digest(host,changes,{})&&guard(),"host reversal exact review changed");
        auto id=++next_operation_;
        static_cast<void>(apply(id,changes,host.actor,host.reversal->direction,Intent::Typed,host.reversal->original_operation,std::nullopt,std::nullopt,{},host,guard));
        return host_requests_.at(host.request_id);
    }
    bool undo(U64 original, std::string_view actor) {
        require(std::none_of(host_requests_.begin(),host_requests_.end(),[&](const auto& entry){return entry.second.operation==original;}),"host-reviewed reversal required");
        U64 id = ++next_operation_;
        auto& o = originals_.at(original);
        // Unknown exec read set: strict generation; typed fixture steps
        // may undo over unrelated changes only after exact path validation.
        if (o.undone || (o.native&&!native_heads_current()) || (o.intent == Intent::ExecNet && generation_ != o.committed_generation)
            || std::any_of(o.changes.begin(),o.changes.end(),[&](const Delta& d){return known_head(d.path).revision!=o.committed_generation;})) {
            event(id, actor, "undo", "conflict", original); return false;
        }
        std::vector<Delta> backwards;
        for (const auto& d : o.changes) backwards.push_back({d.path, d.after, d.before});
        if (!apply(id, backwards, actor, "undo",o.intent,original)) return false;
        return true;
    }
    bool redo(U64 original, std::string_view actor) {
        require(std::none_of(host_requests_.begin(),host_requests_.end(),[&](const auto& entry){return entry.second.operation==original;}),"host-reviewed reversal required");
        U64 id = ++next_operation_;
        auto& o = originals_.at(original);
        if (!o.undone || o.undo_generation != generation_ || (o.native&&!native_heads_current())) { event(id, actor, "redo", "conflict", original); return false; }
        if (!apply(id, o.changes, actor, "redo",o.intent,original)) return false;
        return true;
    }
    NativeStage fixture_begin_native(const std::vector<Path>& selected={}) {
        auto view=begin(Intent::ExecNet);
        std::set<Path> selection;
        if(selected.empty()) {
            for(const auto& [path,head]:view.expected)if(head.version)selection.insert(path);
        }else {
            for(const auto& path:selected) {
                static_cast<void>(components(path));auto it=view.expected.find(path);
                require(it!=view.expected.end()&&it->second.version&&selection.insert(path).second,
                    "native input must be exact existing protected path");
            }
        }
        U64 selected_bytes=0,known_count=0;
        for(const auto& [path,head]:view.expected){static_cast<void>(path);if(head.version)++known_count;}
        std::map<Path,Fd> pins;
        bool nested=false;
        for(const auto& path:selection) {
            const auto& head=view.expected.at(path);
            auto bytes=versions_.describe(*head.version).size;
            require(bytes<=2*1024*1024-selected_bytes&&pins.size()<256,"native selected input budget");
            selected_bytes+=bytes;nested=nested||path.find('/')!=Path::npos;
            versions_.materialize(*head.version,view.upper_,path);
            auto fd=view.upper_.open(path);require(fd.has_value(),"staged baseline missing");
            pins.emplace(path,std::move(*fd));
        }
        require(view.upper_.fixture_regular_files().size()==pins.size(),"native fixture baseline manifest mismatch");
        return NativeStage(std::move(view),std::move(pins),selection.size()==known_count,nested);
    }
    NativeSeal fixture_seal_native(NativeStage& stage) {
        auto& view=stage.view_;
        require(stage.complete_&&stage.success_&&!stage.sealed_&&view.versions_==&versions_
                &&view.base==generation_&&!recovery_required_,"native fixture is not successful/quiescent/current");
        require(view.upper_.identity()==stage.root_identity_,"staged root identity changed");
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"live protected state drift");
        auto names=view.upper_.fixture_regular_files();
        std::map<Path,Fd> after;std::map<Path,Stamp> after_stamps;
        for(const auto& path:names) {
            auto f=view.upper_.open(path);require(f.has_value(),"native after image missing");
            after_stamps.emplace(path,stamp(*f));after.emplace(path,std::move(*f));
        }
        NativeSeal result{Pending{generation_,Intent::ExecNet,{}},{},{},stage.trace_.drain()};
        std::set<Path> verified_moves;
        // Missing unselected inputs are not deletions. A program that
        // creates a path known to exist outside its reviewed baseline has
        // no valid before-image admission for this native view.
        for(const auto& [path,fd]:after) {
            static_cast<void>(fd);
            auto it=view.expected.find(path);
            require(it==view.expected.end()||!it->second.version||stage.pins_.contains(path),
                "native child wrote unselected existing protected input");
            // A currently occupied ordinary output path is also an existing
            // file, not a new generated name. No selected before-image means
            // the entire native seal is incomplete, even with equal bytes.
            if(!stage.pins_.contains(path))
                require(!live_.open(path),"native new path collides with an unreviewed existing file");
        }
        for(const auto& [path,pin]:stage.pins_) {
            static_cast<void>(pin);const auto& head=view.expected.at(path);
            auto found=after.find(path);
            if(found==after.end()) {
                view.overlay_[path]={};result.effects.push_back({path,EffectKind::ProtectedDelete,std::nullopt});
            } else {
                view.overlay_[path]=Slot::upper(path);
                auto current=view.upper_.open(path);
                require(current&&stamp(*current)==after_stamps.at(path),"native after entry drifted");
                if(!versions_.equal(head.version,current))
                    result.effects.push_back({path,EffectKind::ProtectedChange,std::nullopt});
            }
        }
        for(const auto& [path,fd]:after) {
            auto known=view.expected.find(path);
            view.overlay_[path]=Slot::upper(path);
            auto actual=stamp(fd);require(actual==after_stamps.at(path),"native after FD drifted");
            std::optional<Path> original;
            for(const auto& [old,pin]:stage.pins_) {
                auto origin=stamp(pin); // open pin prevents ordinary inode reuse
                if(old!=path&&origin.dev==actual.dev&&origin.ino==actual.ino) {
                    require(!original&&bytes_equal(pin,fd),"ambiguous original staged inode");
                    original=old;
                }
            }
            if(original) {
                auto old=view.expected.at(*original).version;
                auto candidate=view.upper_.open(path);
                if(versions_.equal(old,candidate))view.overlay_[path]=Slot::lower(*old);
            }
            if(known!=view.expected.end()&&known->second.version) {
                if(original){
                    auto row=std::find_if(result.effects.begin(),result.effects.end(),[&](const FileEffect& e){return e.path==path;});
                    if(row!=result.effects.end()){row->kind=EffectKind::ProvenMoveToProtected;row->origin=original;
                        row->staged_move_id=std::pair<U64,U64>{actual.dev,actual.ino};}
                    else result.effects.push_back({path,EffectKind::ProvenMoveToProtected,original,std::pair<U64,U64>{actual.dev,actual.ino}});
                }
                continue;
            }
            if(original) {
                // A new name is not an ordinary generated file only when
                // we can prove a previously protected staged inode moved.
                verified_moves.insert(path);
                result.effects.push_back({path,EffectKind::ProvenMoveToNew,original,std::pair<U64,U64>{actual.dev,actual.ino}});
            } else {
                stage.ordinary_.emplace(path,actual);
                result.ordinary.push_back(path);
                result.effects.push_back({path,EffectKind::OrdinaryOutput,std::nullopt});
            }
        }
        result.pending=build_pending(view,{},generation_,verified_moves);
        require(view.upper_.fixture_regular_files()==names,"native after file set drifted while sealing");
        for(const auto& [path,s]:after_stamps) {
            auto f=view.upper_.open(path);require(f&&stamp(*f)==s,"native after image changed while sealing");
        }
        for(const auto& [path,head]:heads_)require(stamp_still(path,head),"native live drift while sealing");
        std::vector<Path> selected;
        for(const auto& [path,pin]:stage.pins_){static_cast<void>(pin);selected.push_back(path);}
        result.pending.native=NativeEvidence{result.trace.available,result.trace.incomplete,
            result.trace.hints.size(),result.effects,stage.complete_known_base_,std::move(selected)};
        verify_native_evidence(*result.pending.native,result.pending.changes);
        stage.sealed_=true;
        return result;
    }
    void fixture_publish_native_output(NativeStage& stage,const Path& path) {
        require(stage.sealed_&&stage.success_&&stage.ordinary_.contains(path),"not a reviewed ordinary fixture output");
        auto f=stage.view_.upper_.open(path);
        require(f&&stamp(*f)==stage.ordinary_.at(path),"ordinary fixture output drift");
        ordinary_output(stage.view_,path);
        stage.ordinary_.erase(path);
    }
    void ordinary_output(const View& view, const Path& name) {
        require(!heads_.contains(name) && !live_.open(name), "ordinary output cannot overwrite protected/live file");
        require(view.versions_ == &versions_, "inactive view");
        auto slot = view.resolve(name);
        require(slot.kind == Slot::Kind::Upper, "ordinary upper output missing");
        auto source = view.upper_file(slot);
        auto target = copy_.duplicate(source,live_,name);
        apply_metadata(target, metadata(source));
        checked(::fsync(target.get()), "fsync ordinary output");
        live_.flush_parent(name);
        // No version, operation, protected generation, or undo side effect.
    }
};
} // namespace wte

namespace {
using namespace wte;
// Pure policy/contract tests use in-memory handles, never claim native
// Windows/macOS I/O or actual reflink performance.
class FakeCopyPrimitive {
public:
    using Handle=unsigned;
    using Target=unsigned;
    enum Mode { Clone, UnsupportedAbsent, UnsupportedOwned, Failed, Conflict, Alias, Drift, ShortStream };
    Mode mode;
    std::string data[2]{"portable receipt payload",""};
    fs::Proof proof[2]{
        {{{fs::Host::Darwin,{1,0},{0x40,0x10}},23,0600,{1,2},{3,4}},1,true,true,true},
        {{{fs::Host::Darwin,{1,0},{0x40,0x11}},0,0600,{1,2},{3,4}},1,true,true,true}
    };
    unsigned stream_calls=0;
    explicit FakeCopyPrimitive(Mode choice):mode(choice){proof[0].stamp.bytes=data[0].size();}
    fs::Proof inspect(Handle h) const{return proof[h];}
    fs::Strategy plan(Target,const fs::Proof&)const{return fs::Strategy::DarwinCloneChild;}
    fs::CloneAttempt<Handle> try_clone(Handle src,Target dst,const fs::Proof&,fs::Strategy) {
        if(mode==Failed)return {fs::CloneOutcome::Failed,std::nullopt,std::nullopt};
        if(mode==Conflict)return {fs::CloneOutcome::Conflict,std::nullopt,std::nullopt};
        if(mode==UnsupportedAbsent||mode==Drift||mode==ShortStream)
            return {fs::CloneOutcome::Unsupported,std::nullopt,std::nullopt};
        if(mode==UnsupportedOwned)return {fs::CloneOutcome::Unsupported,dst,proof[dst].stamp.id};
        if(mode==Alias)return {fs::CloneOutcome::Success,src,proof[src].stamp.id};
        data[dst]=data[src];proof[dst].stamp.bytes=proof[src].stamp.bytes;
        return {fs::CloneOutcome::Success,dst,proof[dst].stamp.id};
    }
    Handle stream_target(Target dst,fs::CloneAttempt<Handle>&& a,const fs::Proof&) {
        if(a.owned_target)require(*a.owned_target==dst&&a.owned_identity==proof[dst].stamp.id,"fake invalid owned target");
        data[dst].clear();proof[dst].stamp.bytes=0;return dst;
    }
    U64 stream(Handle src,Handle dst,U64 n) {
        ++stream_calls;data[dst]=data[src];proof[dst].stamp.bytes=n;
        if(mode==Drift)++proof[src].stamp.changed[0];
        return mode==ShortStream?n-1:n;
    }
    void flush(Handle)const{}
    bool bound(Target target,Handle h)const{return target==h;}
    bool equal_bytes(Handle a,Handle b)const{return data[a]==data[b];}
};
#include "wte_engine_host_driver.inc"
void run_fs_capability() {
    fs::CapabilityFacts refs{fs::Host::Windows,fs::Volume::ReFS};
    refs.local_same_volume=true;refs.checked_ordinary_metadata=true;
    refs.block_refcounts=true;refs.integrity_match=true;refs.sparse_plain=true;refs.cluster_bytes=4096;
    require(fs::choose(refs)==fs::Strategy::Disabled,"unadmitted Windows candidate active");
    refs.host_admitted=true; // synthetic planning ONLY
    require(fs::choose(refs)==fs::Strategy::RefsExtents,"ReFS plan failed");
    auto ntfs=refs;ntfs.volume=fs::Volume::NTFS;
    require(fs::choose(ntfs)==fs::Strategy::Stream,"NTFS misreported block clone");
    auto unsupported=refs;unsupported.block_refcounts=false;
    require(fs::choose(unsupported)==fs::Strategy::Stream,"refcount missing clone fallback");
    unsupported=refs;unsupported.integrity_match=false;
    require(fs::choose(unsupported)==fs::Strategy::Stream,"integrity mismatch attempted native clone");
    unsupported=refs;unsupported.sparse_plain=false;
    require(fs::choose(unsupported)==fs::Strategy::Disabled,"unverified sparse metadata flattened");
    unsupported=refs;unsupported.local_same_volume=false;
    require(fs::choose(unsupported)==fs::Strategy::Disabled,"cross-volume plan admitted");
    fs::RefsRanges ranges((5ULL<<30)+123,4096);
    U64 cursor=0;unsigned count=0;
    while(auto next=ranges.next(cursor)) {
        require(next->offset==cursor&&next->length>0&&next->length<(1ULL<<32)
            &&next->length%4096==0,"unsafe ReFS extent plan");
        cursor+=next->length;++count;
    }
    require(count==2&&cursor==(5ULL<<30)&&ranges.streamed_tail().length==123
        &&ranges.streamed_tail().offset==cursor&&ranges.eof()==cursor+123,"ReFS tail plan");
    fs::RefsRanges tiny(123,65536);
    require(!tiny.next(0)&&tiny.streamed_tail().length==123,"short ReFS file not streamed");
    fs::CapabilityFacts apfs{fs::Host::Darwin,fs::Volume::APFS};
    apfs.local_same_volume=true;apfs.checked_ordinary_metadata=true;apfs.clone_volume_flag=true;apfs.absent_leaf=true;
    require(fs::choose(apfs)==fs::Strategy::Disabled,"unadmitted Darwin candidate active");
    apfs.host_admitted=true;
    require(fs::choose(apfs)==fs::Strategy::DarwinCloneChild,"Darwin absent-child plan");
    apfs.absent_leaf=false;
    require(fs::choose(apfs)==fs::Strategy::Disabled,"Darwin clone target collision allowed");
    apfs.absent_leaf=true;apfs.clone_volume_flag=false;
    require(fs::choose(apfs)==fs::Strategy::Stream,"Darwin missing volume capability misreported");
    fs::FileStamp a{{fs::Host::Windows,{1,0},{100,1}},3,0,{1,2},{3,4}};
    auto renamed=a;renamed.changed={10,20};
    require(fs::same_renamed_object(a,renamed),"rename change stamp misclassified");
    renamed.id.object[1]=2;
    require(!fs::same_renamed_object(a,renamed),"128-bit ReFS identity truncated");
    renamed=a;renamed.modified={9,9};
    require(!fs::same_renamed_object(a,renamed),"mtime drift accepted");
    for(auto mode:{FakeCopyPrimitive::Clone,FakeCopyPrimitive::UnsupportedAbsent,FakeCopyPrimitive::UnsupportedOwned,
        FakeCopyPrimitive::Failed,FakeCopyPrimitive::Conflict,FakeCopyPrimitive::Alias,FakeCopyPrimitive::Drift,FakeCopyPrimitive::ShortStream}) {
        FakeCopyPrimitive fake(mode);CopyStats stats;
        bool ok=true;
        try{static_cast<void>(fs::verified_copy(fake,0,1,false,stats));}
        catch(const std::exception&){ok=false;}
        bool expect=mode==FakeCopyPrimitive::Clone||mode==FakeCopyPrimitive::UnsupportedAbsent||mode==FakeCopyPrimitive::UnsupportedOwned;
        require(ok==expect,"portable receipt/failure case differs");
        if(mode==FakeCopyPrimitive::Failed||mode==FakeCopyPrimitive::Conflict||mode==FakeCopyPrimitive::Alias)
            require(fake.stream_calls==0,"fatal clone/alias incorrectly fell back");
        if(expect) {
            require(stats.logical_bytes==fake.data[0].size(),"copy receipt size");
            require(stats.reflinked==(mode==FakeCopyPrimitive::Clone?1:0),"synthetic clone state");
        }
    }
    // Real Linux in private fixture. Existing handles cannot be used after
    // someone adds a hardlink; no clone or fallback is permitted.
    Fixture fixture;auto root=fixture.get();
    write_new(root,"source","actual independent source");
    Copier copier(false);auto src=root.open("source");
    auto dst=copier.duplicate(*src,root,"dest");
    require(stamp(*src).ino!=stamp(dst).ino,"Linux primitive produced alias");
    overwrite(root,"dest","modified independent destination");
    require(read_text(root,"source")=="actual independent source","clone/copy write touched source");
    auto attempts=copier.stats.attempted,bytes=copier.stats.logical_bytes;
    root.fixture_hardlink("link","source");
    bool rejected=false;
    try{static_cast<void>(copier.duplicate(*src,root,"rejected"));}
    catch(const std::exception&){rejected=true;}
    require(rejected&&!root.open("rejected")&&copier.stats.attempted==attempts
        &&copier.stats.logical_bytes==bytes,"open-handle hardlink not rejected before operation");
    root.fixture_remove_link("link");
    rejected=false;
    try{static_cast<void>(copier.duplicate(*src,root,"dest"));}
    catch(const std::exception&){rejected=true;}
    require(rejected&&read_text(root,"dest")=="modified independent destination","existing destination overwritten");
    root.fixture_symlink("redirect","source");
    rejected=false;
    try{static_cast<void>(copier.duplicate(*src,root,"redirect"));}
    catch(const std::exception&){rejected=true;}
    require(rejected&&read_text(root,"source")=="actual independent source","symlink followed");
    root.fixture_remove_link("redirect");
    Copier forced(true);static_cast<void>(forced.duplicate(*src,root,"forced"));
    require(forced.stats.attempted==0&&forced.stats.fallback==1&&read_text(root,"forced")==read_text(root,"source"),
        "actual forced stream failure");
    std::cout<<"PASS portable candidate planner and 8 contract cases (synthetic Windows/Darwin only); "
        "Linux handle proof, hardlink, collision, symlink, independent bytes\n"
        <<"Linux actual materialization clone_success="<<copier.stats.reflinked
        <<" stream_copies="<<copier.stats.fallback<<" force_stream_copies="<<forced.stats.fallback<<'\n';
}
void storage_pressure_case(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));auto versions=root.child("versions");
    static_cast<void>(root.child("journal-storage"));
    const Path py=".venv/lib/p.bin",node="node_modules/p/index.bin";
    write_new(live,py,"shared payload");write_new(live,node,"shared payload");
    for(const auto& path:{py,node}){
        auto f=live.open(path,true);auto m=metadata(*f);m.modified={1'700'010'000,9'000};
        apply_metadata(*f,m);checked(::fsync(f->get()),"sync identical input metadata");
    }
    write_new(live,"input.txt","base-input");
    write_new(live,"ordinary.bin","ordinary live output");
    write_new(live,"v-999","ordinary version-like filename");
    auto ordinary=stamp(*live.open("ordinary.bin")),named=stamp(*live.open("v-999"));
    Copier copy(true);StoragePolicy policy;policy.reuse_identical=true;
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {py,node,"input.txt"},root.reopen_child("journal-storage"),false,kind,policy);
    auto initial=e.storage_stats();
    require(initial.retained_versions==2&&e.version_count()==2
        &&initial.retained_bytes==std::string_view("shared payload").size()+std::string_view("base-input").size()
        &&copy.stats.logical_bytes==initial.retained_bytes
        &&stamp(*live.open(py)).ino!=stamp(*live.open(node)).ino,
        "exact immutable data reuse did not avoid duplicate capture");
    auto view=e.begin(Intent::Typed);view.replace(py,"edited dependency");
    require(e.commit(e.seal(view),"actor")==1&&e.storage_stats().retained_versions==3
        &&read_text(live,node)=="shared payload","retained dependency edit alias");
    require(e.undo(1,"owner")&&e.redo(1,"owner"),"baseline undo redo");
    auto saved=e.storage_stats();auto base_gen=e.generation();
    VersionId released_id{};
    // A reviewed Pending owns its captured after-image until consumed or
    // dropped. GC must skip it while the pin is live.
    {
        auto draft=e.begin(Intent::Typed);draft.replace("input.txt","abandoned after-image");
        auto pending=e.seal(draft);released_id=pending.changes.at(0).after.value();
        auto status=e.storage_stats();auto g=e.collect_unreferenced();
        require(status.draft_versions==1&&status.pinned_drafts==1&&g.pinned==1&&!g.draft_files,
            "active pending version was reclaimed");
    }
    auto collected=e.collect_unreferenced();
    require(collected.draft_files==1&&collected.draft_bytes==std::string_view("abandoned after-image").size()
        &&!versions.open("v-"+std::to_string(released_id))&&e.storage_stats().retained_versions==saved.retained_versions
        &&e.generation()==base_gen,"abandoned known draft not collected");
    // Same exact after-image of two active views is shared as an immutable
    // content version, not as a mutable live inode. Dropping one receipt
    // must not release the other; committing one promotes the common ref.
    std::optional<Pending> p1,p2;
    {
        auto a=e.begin(Intent::Typed),b=e.begin(Intent::Typed);
        a.replace("input.txt","common draft");b.replace(node,"common draft");
        a.set_metadata("input.txt",0600,{1'700'111'222,33'000});
        b.set_metadata(node,0600,{1'700'111'222,33'000});
        p1=e.seal(a);auto count=e.version_count();p2=e.seal(b);
        require(p1->changes.front().after==p2->changes.front().after&&e.version_count()==count,
            "identical pinned after-images copied twice");
    }
    p1.reset();auto g=e.collect_unreferenced();
    require(!g.draft_files&&g.pinned==1,"second live pin not respected");
    auto committed=e.commit(std::move(*p2),"second-actor");p2.reset();
    require(committed&&!e.collect_unreferenced().draft_files&&e.storage_stats().draft_versions==0
        &&read_text(live,node)=="common draft"&&read_text(live,py)=="edited dependency","retained shared ref collected");
    // A strict logical retained/draft version quota refuses before capture.
    auto oversized=e.begin(Intent::Typed);oversized.replace("input.txt",std::string(512,'x'));
    auto before=e.storage_stats();auto before_count=e.version_count();auto gen=e.generation();
    auto quota=policy;quota.max_version_bytes=before.retained_bytes+1;e.fixture_storage_policy(quota);
    bool denied=false;try{static_cast<void>(e.seal(oversized));}catch(const StorageDenied&){denied=true;}
    require(denied&&e.version_count()==before_count&&e.generation()==gen&&read_text(live,"input.txt")=="base-input",
        "version quota admitted extra protected copy");
    // A real fstatvfs availability probe, reserve floor intentionally
    // larger than any real reported free space. No disk-filling/ENOSPC claim.
    auto actual=e.storage_available();quota=policy;quota.free_floor=std::numeric_limits<U64>::max();
    e.fixture_storage_policy(quota);
    denied=false;try{static_cast<void>(e.seal(oversized));}catch(const StorageDenied&){denied=true;}
    require(actual>0&&denied&&e.version_count()==before_count&&e.generation()==gen,"free-space headroom guard did not refuse");
    e.fixture_storage_policy(policy);
    auto stage=e.begin(Intent::Typed);stage.replace("input.txt","stage quota after");
    auto sealed=e.seal(stage);
    quota=policy;quota.max_staged_post_bytes=1;e.fixture_storage_policy(quota);
    require(!e.commit(std::move(sealed),"stage-quota")&&e.events().back().state=="storage_blocked"
        &&e.generation()==gen&&read_text(live,"input.txt")=="base-input","stage quota published data");
    require(e.collect_unreferenced().draft_files==1,"unreferenced stage-blocked draft not reclaimable");
    e.fixture_storage_policy(policy);
    // Name-shaped unknown files must count against quota, not get silently
    // swept; a known but changed draft is also kept for investigation.
    write_new(versions,"v-9999","unknown orphan");
    VersionId changed{};
    {auto v=e.begin(Intent::Typed);v.replace("input.txt","changed draft candidate");auto p=e.seal(v);changed=p.changes.front().after.value();}
    e.fixture_change_draft_stamp(changed);
    auto unknown=e.storage_stats();auto protected_count=unknown.retained_versions;g=e.collect_unreferenced();
    require(g.changed==1&&!g.draft_files&&unknown.unknown_files==1&&versions.open("v-9999")
        &&versions.open("v-"+std::to_string(changed))&&e.storage_stats().retained_versions==protected_count,
        "GC removed unproven or historical file");
    quota=policy;quota.max_version_bytes=e.history_bytes()+unknown.unknown_bytes-1;e.fixture_storage_policy(quota);
    denied=false;try{static_cast<void>(e.seal(oversized));}catch(const StorageDenied&){denied=true;}
    require(denied&&versions.open("v-9999"),"unknown storage bypassed quota or was deleted");
    require(stamp(*live.open("ordinary.bin"))==ordinary&&stamp(*live.open("v-999"))==named,
        "GC traversed ordinary live outputs");
    std::cout<<"PASS storage guards/dedup/pins/draft GC backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")
        <<" initial_version_bytes="<<initial.retained_bytes<<" initial_unique="<<initial.retained_versions
        <<" reclaimed_abandoned_bytes="<<collected.draft_bytes<<" protected_history_versions="<<protected_count
        <<" unknown_bytes="<<unknown.unknown_bytes<<'\n';
}
void stage_gc_crash_case(JournalKind kind,Fault fault,bool tamper) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    auto storage=root.child("journal-storage");
    write_new(live,"protected.txt","restore exact original");write_new(live,"ordinary.txt","leave ordinary bytes");
    auto output_stamp=stamp(*live.open("ordinary.txt"));
    auto child=::fork();if(child<0)sysfail("fork terminal GC");
    if(child==0) {
        try {
            Copier copy(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
                copy,{"protected.txt"},root.reopen_child("journal-storage"),false,kind);
            auto view=e.begin(Intent::Typed);view.erase("protected.txt");e.fixture_fault(fault);
            static_cast<void>(e.commit(e.seal(view),"delete-protected"));::_exit(78);
        }catch(const std::exception& e){std::cerr<<e.what()<<'\n';::_exit(79);}
    }
    int status{};while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait stage GC");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"GC crash boundary missed");
    write_new(storage,"stage-999","unrecognized staging-like file");
    auto versions=root.reopen_child("versions");write_new(versions,"v-9999","unregistered restart orphan");
    Copier copy(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
        copy,{},root.reopen_child("journal-storage"),true,kind);
    if(fault==Fault::AfterFirstPublish){
        require(e.needs_recovery()&&storage.open("stage-1"),"pending delete receipt missing");
        bool denied=false;try{static_cast<void>(e.collect_unreferenced());}catch(const std::exception&){denied=true;}
        require(denied&&storage.open("stage-1")&&stamp(*live.open("ordinary.txt"))==output_stamp,
            "GC touched unresolved staged delete");
        require(e.recover_pending(),"pending operation recovery");
        std::cout<<"PASS pending GC refused; exact staged delete recoverable\n";return;
    }
    require(fault==Fault::AfterCommit&&!e.needs_recovery()&&e.generation()==1&&storage.open("stage-1"),
        "terminal delete receipt did not survive crash");
    if(tamper){
        auto f=storage.open("stage-1");auto original=metadata(*f);auto original_stamp=stamp(*f);
        // Identical data and restored mtime/mode are not an exact terminal
        // receipt: a later write changed ctime. Never erase by bytes alone.
        ::usleep(2000);
        overwrite(storage,"stage-1","restore exact original");
        auto changed=storage.open("stage-1",true);apply_metadata(*changed,original);
        checked(::fsync(changed->get()),"sync changed receipt fixture");
        require(metadata(*changed)==original&&stamp(*changed)!=original_stamp,"test stage did not change stamp");
    }
    auto report=e.collect_unreferenced();
    require(report.stage_files==(tamper?0:1)&&report.changed==(tamper?1:0)
        &&storage.open("stage-1").has_value()==tamper&&storage.open("stage-999")
        &&e.storage_stats().retained_versions==1&&e.storage_stats().unknown_files==1&&versions.open("v-9999"),
        "GC discarded unknown stage, changed stage, unknown version or history");
    require(e.undo(1,"owner")&&read_text(live,"protected.txt")=="restore exact original"
        &&e.redo(1,"owner")&&!live.open("protected.txt")&&stamp(*live.open("ordinary.txt"))==output_stamp,
        "staging GC broke durable undo redo or ordinary result");
    std::cout<<"PASS terminal staging GC "<<(tamper?"changed receipt held":"exact receipt reclaimed")
        <<" stage_bytes="<<report.stage_bytes<<" preserved protected history and ordinary output\n";
}
void gc_journal_drift_case(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));auto versions=root.child("versions");auto storage=root.child("journal-storage");
    write_new(live,"a.txt","before");Copier copy(true);
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"a.txt"},root.reopen_child("journal-storage"),false,kind);
    VersionId orphan{};
    {auto v=e.begin(Intent::Typed);v.replace("a.txt","unreferenced after");auto p=e.seal(v);orphan=p.changes.front().after.value();}
    if(kind==JournalKind::Binary){
        auto f=storage.open("journal",true);require(f.has_value(),"fixture journal missing");
        require(::lseek(f->get(),0,SEEK_END)>=0,"append journal drift");write_all(*f,"x",1);
        checked(::fsync(f->get()),"sync external journal drift");
    }else {
#ifdef WTE_WITH_SQLITE
        Db external(storage);
        // Change application metadata without changing generation, to prove
        // that data_version catches even external SQL state-preserving edits.
        external.exec("UPDATE frames SET crc=crc+1 WHERE seq=1");
#else
        throw std::runtime_error("SQLite unavailable");
#endif
    }
    bool refused=false;try{static_cast<void>(e.collect_unreferenced());}catch(const std::exception&){refused=true;}
    require(refused&&versions.open("v-"+std::to_string(orphan))&&read_text(live,"a.txt")=="before",
        "GC proceeded against changed journal");
    std::cout<<"PASS GC refused after journal drift; unreferenced-looking version held\n";
}
void run_storage_pressure(JournalKind kind){
    storage_pressure_case(kind);
    stage_gc_crash_case(kind,Fault::AfterCommit,false);
    stage_gc_crash_case(kind,Fault::AfterCommit,true);
    stage_gc_crash_case(kind,Fault::AfterFirstPublish,false);
    gc_journal_drift_case(kind);
}
// Ordinary outputs are not protected on creation. A subsequent explicit
// tool mutation may obtain an exact before-image in its own operation.
void existing_output_case(JournalKind kind){
    require(sha256_bytes("")=="e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"&&
        sha256_bytes("abc")=="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"&&
        sha256_bytes(std::string(1000,'a'))=="41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3",
        "SHA-256 fixture vectors differ");
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"input.txt","original input");Copier copy(true);U64 deletion{};
    Metadata original{};U64 final_generation{};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
            {"input.txt"},root.reopen_child("journal-storage"),false,kind);
        auto outputs=e.begin(Intent::ExecNet);
        outputs.create("result.txt","generated result");outputs.create("comparison.txt","other result");
        outputs.create("move.txt","renamed result");outputs.create("untouched.txt","ordinary unrelated");
        for(const auto& path:{"result.txt","comparison.txt","move.txt","untouched.txt"})e.ordinary_output(outputs,path);
        require(!e.commit(e.seal(outputs),"generator")&&e.generation()==0&&e.version_count()==1
            &&e.events().back().state=="conversation_only","ordinary initial output recorded as history");
        original=metadata(*live.open("result.txt"));
        auto reviewed=e.review_existing("result.txt");
        auto pending=e.prepare_existing(std::move(reviewed),ExistingAction::Delete);
        require(e.generation()==0&&e.storage_stats().retained_versions==1&&e.storage_stats().pinned_drafts==1
            &&pending.adopted.size()==1&&pending.changes.size()==1&&live.open("result.txt"),"before-image admitted as standalone history");
        bool denied=false;try{static_cast<void>(e.prepare_existing(std::move(reviewed),ExistingAction::Delete));}catch(const std::exception&){denied=true;}
        require(denied,"existing source review replayed");
        deletion=e.commit(std::move(pending),"explicit-delete").value();
        require(!live.open("result.txt")&&e.storage_stats().retained_versions==2&&e.generation()==1,"explicit later deletion not protected");
        require(e.undo(deletion,"undo")&&read_text(live,"result.txt")=="generated result"&&metadata(*live.open("result.txt"))==original,
            "undo later deletion lost original output bytes/metadata");
        require(e.redo(deletion,"redo")&&!live.open("result.txt"),"redo later deletion failed");
        std::cout<<"PASS ordinary creations unversioned; explicit later deletion retained exact before-image and undo/redo\n";
        auto n=e.version_count();auto g=e.generation();
        auto no_op=e.prepare_existing(e.review_existing("comparison.txt"),ExistingAction::Replace,"other result");
        require(no_op.changes.empty()&&no_op.adopted.empty()&&e.version_count()==n&&!e.commit(std::move(no_op),"no-op")
            &&e.generation()==g&&e.version_count()==n,"no-op enrolled ordinary output in history");
        auto edited=e.commit(e.prepare_existing(e.review_existing("comparison.txt"),ExistingAction::Replace,"updated result"),"explicit-edit").value();
        require(read_text(live,"comparison.txt")=="updated result"&&e.undo(edited,"undo")&&read_text(live,"comparison.txt")=="other result"
            &&e.redo(edited,"redo")&&read_text(live,"comparison.txt")=="updated result","existing edit/reversal mismatch");
        denied=false;try{static_cast<void>(e.prepare_existing(e.review_existing("move.txt"),ExistingAction::Rename,{},"untouched.txt"));}catch(const std::exception&){denied=true;}
        require(denied&&read_text(live,"untouched.txt")=="ordinary unrelated","unreviewed occupied target overwritten");
        auto moved=e.commit(e.prepare_existing(e.review_existing("move.txt"),ExistingAction::Rename,{},"moved.txt"),"explicit-rename").value();
        require(!live.open("move.txt")&&read_text(live,"moved.txt")=="renamed result"
            &&e.undo(moved,"undo")&&!live.open("moved.txt")&&read_text(live,"move.txt")=="renamed result"
            &&e.redo(moved,"redo")&&!live.open("move.txt")&&read_text(live,"moved.txt")=="renamed result","existing rename lineage mismatch");
        require(read_text(live,"untouched.txt")=="ordinary unrelated","unrelated ordinary output changed");
        final_generation=e.generation();
        std::cout<<"PASS no-op no history, explicit edit/rename reversible, unreviewed existing destination refused\n";
    }
    Engine reopened(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {},root.reopen_child("journal-storage"),true,kind);
    require(reopened.generation()==final_generation&&reopened.storage_stats().retained_versions==5
        &&!live.open("result.txt")&&read_text(live,"comparison.txt")=="updated result"
        &&read_text(live,"moved.txt")=="renamed result"&&read_text(live,"untouched.txt")=="ordinary unrelated",
        "existing protection replay did not preserve exact operation state");
    require(reopened.undo(deletion,"later undo")&&metadata(*live.open("result.txt"))==original
        &&read_text(live,"result.txt")=="generated result","reopened typed undo over unrelated committed writes failed");
    std::cout<<"PASS journal reopen preserves later-existing receipt and independent ordinary files\n";
}
void existing_conflict_case(JournalKind kind){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"input.txt","input");write_new(live,"result.txt","old generated");Copier copy(true);
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"input.txt"},root.reopen_child("journal-storage"),false,kind);
    auto review=e.review_existing("result.txt");auto old=metadata(*live.open("result.txt"));
    // Same bytes and mtime in a different inode must not replay the owner review.
    write_new(live,"competing.txt","old generated");auto f=live.open("competing.txt",true);apply_metadata(*f,old);checked(::fsync(f->get()),"fixture competitor fsync");f.reset();
    live.rename_file("competing.txt","result.txt");
    bool denied=false;try{static_cast<void>(e.prepare_existing(std::move(review),ExistingAction::Delete));}catch(const std::exception&){denied=true;}
    require(denied&&e.version_count()==1&&read_text(live,"result.txt")=="old generated","source identity ABA accepted");
    auto pending=e.prepare_existing(e.review_existing("result.txt"),ExistingAction::Delete);
    overwrite(live,"result.txt","competing writer");
    require(!e.commit(std::move(pending),"stale-delete")&&e.generation()==0&&read_text(live,"result.txt")=="competing writer"
        &&e.storage_stats().retained_versions==1,"competing writer overwritten or baseline retained");
    auto gc=e.collect_unreferenced();require(gc.draft_files==1&&e.version_count()==1,"conflict draft was not separately collectable");
    live.fixture_symlink("link.txt","result.txt");
    denied=false;try{static_cast<void>(e.review_existing("link.txt"));}catch(const std::exception&){denied=true;}
    require(denied&&e.generation()==0&&read_text(live,"result.txt")=="competing writer","unsafe linked existing target admitted");
    std::cout<<"PASS existing source stamp ABA, post-review drift, linked path denied; only abandoned draft collected\n";
}
void existing_crash_case(JournalKind kind,Fault point){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"input.txt","input");write_new(live,"result.txt","prior generated artifact");write_new(live,"other.txt","unrelated ordinary");
    Copier copy(true);auto original=metadata(*live.open("result.txt"));
    {Engine init(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"input.txt"},root.reopen_child("journal-storage"),false,kind);}
    auto child=::fork();if(child<0)sysfail("existing crash child");
    if(child==0){try{
        Copier child_copy(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),child_copy,
            {},root.reopen_child("journal-storage"),true,kind);
        e.fixture_fault(point);auto pending=e.prepare_existing(e.review_existing("result.txt"),ExistingAction::Delete);
        static_cast<void>(e.commit(std::move(pending),"fault"));::_exit(76);
    }catch(...){::_exit(81);}}
    int status{};while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait existing crash child");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"fault injection did not reach existing durable boundary");
    Engine reopened(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {},root.reopen_child("journal-storage"),true,kind);
    require(reopened.needs_recovery()&&reopened.recover_pending()&&reopened.generation()==1&&!live.open("result.txt")&&
        reopened.undo(1,"undo-recovered")&&read_text(live,"result.txt")=="prior generated artifact"&&metadata(*live.open("result.txt"))==original
        &&read_text(live,"other.txt")=="unrelated ordinary","existing crash recovery replay or reversal differed");
    std::cout<<"PASS existing before-image survives process fault and recovery without rerunning producer\n";
}
void native_unreviewed_ordinary_collision(JournalKind kind){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"input.txt","known");write_new(live,"only-output.txt","ordinary-only");
    Copier copy(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"input.txt"},root.reopen_child("journal-storage"),false,kind);
    auto native=e.fixture_begin_native();native.start(NativeCase::OutputsOnly);require(native.wait(),"native fixture failed");
    bool denied=false;try{static_cast<void>(e.fixture_seal_native(native));}catch(const std::exception&){denied=true;}
    require(denied&&e.generation()==0&&e.version_count()==1&&read_text(live,"only-output.txt")=="ordinary-only"
        &&read_text(live,"input.txt")=="known","unreviewed existing ordinary output treated as new");
    std::cout<<"PASS native seal refused preexisting unselected ordinary name, even identical bytes\n";
}
void run_existing_outputs(JournalKind kind){
    existing_output_case(kind);existing_conflict_case(kind);existing_crash_case(kind,Fault::AfterPrepare);
    existing_crash_case(kind,Fault::AfterFirstPublish);native_unreviewed_ordinary_collision(kind);
}
void native_effect_case(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    std::vector<Path> inputs{"input.txt","delete.txt","source.txt","overwrite-from.txt","overwrite-to.txt",
        "copy-source.txt","mapped.bin","descendant.txt"};
    for(const auto& path:inputs)write_new(live,path,"old-"+path);
    Copier copy(true);
    {
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        inputs,root.reopen_child("journal-storage"),false,kind);
    auto stage=e.fixture_begin_native();
    stage.start(NativeCase::Changes);
    bool refused=false;
    try{static_cast<void>(e.fixture_seal_native(stage));}catch(const std::exception&){refused=true;}
    require(refused&&e.version_count()==inputs.size()&&e.generation()==0,"seal before terminal proof");
    require(stage.wait(),"fixed native child/descendant did not complete");
    auto sealed=e.fixture_seal_native(stage);
    require(sealed.pending.intent==Intent::ExecNet&&sealed.pending.changes.size()==9
        &&e.version_count()==inputs.size()+3&&sealed.ordinary==std::vector<Path>{"generated.bin","same-bytes.bin"},
        "native net changes or outputs misclassified");
    auto effect=[&](const Path& path,EffectKind kind,std::optional<Path> origin=std::nullopt){
        return std::any_of(sealed.effects.begin(),sealed.effects.end(),[&](const FileEffect& x){
            return x.path==path&&x.kind==kind&&x.origin==origin
                &&x.staged_move_id.has_value()==origin.has_value();});
    };
    require(effect("mapped.bin",EffectKind::ProtectedChange)&&effect("descendant.txt",EffectKind::ProtectedChange)
        &&effect("renamed.txt",EffectKind::ProvenMoveToNew,"source.txt")
        &&effect("overwrite-to.txt",EffectKind::ProvenMoveToProtected,"overwrite-from.txt")
        &&effect("same-bytes.bin",EffectKind::OrdinaryOutput)&&effect("copy-source.txt",EffectKind::ProtectedDelete),
        "native effect provenance wrong");
    require(std::none_of(sealed.effects.begin(),sealed.effects.end(),[](const FileEffect& x){return x.path=="temporary.txt";}),
        "transient path created reversible net effect");
    require(read_text(live,"input.txt")=="old-input.txt"&&!live.open("renamed.txt")&&!live.open("generated.bin"),
        "native child modified formal live workspace");
    auto mapped_hints=std::count_if(sealed.trace.hints.begin(),sealed.trace.hints.end(),[](const TraceHint& x){
        return x.path=="mapped.bin"&&(x.mask&IN_MODIFY);});
    auto mapped_changed="Xld-mapped.bin";
    auto id=e.commit(std::move(sealed.pending),"fixed-native-task");
    require(id==1&&read_text(live,"input.txt")=="changed previous input"&&!live.open("delete.txt")
        &&!live.open("source.txt")&&read_text(live,"renamed.txt")=="old-source.txt"
        &&!live.open("overwrite-from.txt")&&read_text(live,"overwrite-to.txt")=="old-overwrite-from.txt"
        &&!live.open("copy-source.txt")&&read_text(live,"mapped.bin")==mapped_changed
        &&read_text(live,"descendant.txt")=="changed by known descendant",
        "native protected post-images differ");
    for(const auto& output:sealed.ordinary)e.fixture_publish_native_output(stage,output);
    auto versions=e.version_count();
    require(e.undo(*id,"owner")&&e.version_count()==versions
        &&read_text(live,"source.txt")=="old-source.txt"&&!live.open("renamed.txt")
        &&read_text(live,"copy-source.txt")=="old-copy-source.txt"&&read_text(live,"same-bytes.bin")=="old-copy-source.txt"
        &&read_text(live,"generated.bin")=="new calculation result"&&read_text(live,"mapped.bin")=="old-mapped.bin",
        "native undo altered ordinary output or failed original byte restoration");
    require(e.redo(*id,"owner")&&e.version_count()==versions&&read_text(live,"mapped.bin")==mapped_changed
        &&read_text(live,"generated.bin")=="new calculation result","native redo reran or lost generated output");
    std::cout<<"PASS native task-bound net effects (fixed child+known descendant) backend="
        <<(kind==JournalKind::Sqlite?"sqlite":"binary")<<" protected_deltas=9 ordinary_outputs=2"
        <<" hint_available="<<sealed.trace.available<<" hint_incomplete="<<sealed.trace.incomplete
        <<" advisory_events="<<sealed.trace.hints.size()<<" mmap_modify_hints="<<mapped_hints
        <<" versions="<<e.version_count()<<" journal_bytes="<<e.journal_bytes()<<'\n';
    }
    Engine reopened(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {},root.reopen_child("journal-storage"),true,kind);
    const auto& evidence=reopened.operation_effects(1);
    require(evidence&&evidence->effects.size()==11&&reopened.version_count()==11&&reopened.generation()==3
        &&std::any_of(evidence->effects.begin(),evidence->effects.end(),[](const FileEffect& f){
            return f.path=="renamed.txt"&&f.kind==EffectKind::ProvenMoveToNew&&f.origin=="source.txt"&&f.staged_move_id.has_value();}),
        "native effect evidence missing after journal reopen");
    std::cout<<"PASS persisted native effect classes and original operation after restart\n";
}
void native_output_failure_cases(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    write_new(live,"input.txt","before");
    Copier copy(true);
    {
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"input.txt"},root.reopen_child("journal-storage"),false,kind);
    auto output=e.fixture_begin_native();output.fixture_disable_hints();output.start(NativeCase::OutputsOnly);
    require(output.wait(),"output-only child");
    auto sealed=e.fixture_seal_native(output);
    require(!sealed.trace.available&&sealed.trace.incomplete&&sealed.pending.changes.empty()
        &&sealed.ordinary==std::vector<Path>{"only-output.txt"}&&e.version_count()==1,
        "missing hints falsely classified protected effect");
    require(!e.commit(std::move(sealed.pending),"output-only")&&e.generation()==0&&e.version_count()==1
        &&e.events().back().state=="conversation_only"&&e.events().back().native
        &&e.events().back().native->effects.size()==1,"output-only native operation created file version");
    e.fixture_publish_native_output(output,"only-output.txt");
    auto failed=e.fixture_begin_native();failed.start(NativeCase::Failed);
    require(!failed.wait(),"fixed failure was successful");
    bool refused=false;
    try{static_cast<void>(e.fixture_seal_native(failed));}catch(const std::exception&){refused=true;}
    require(refused&&e.version_count()==1&&e.generation()==0&&read_text(live,"input.txt")=="before",
        "failed child published side effects");
    auto unsupported=e.fixture_begin_native();unsupported.start(NativeCase::UnknownType);
    require(unsupported.wait(),"unsupported type fixture didn't run");
    refused=false;
    try{static_cast<void>(e.fixture_seal_native(unsupported));}catch(const std::exception&){refused=true;}
    require(refused&&e.version_count()==1&&e.generation()==0&&!live.open("foreign-type"),
        "unverified type entered history");
    auto drift=e.fixture_begin_native();drift.start(NativeCase::OutputsOnly);require(drift.wait(),"external drift fixture");
    overwrite(live,"input.txt","competing writer");
    refused=false;try{static_cast<void>(e.fixture_seal_native(drift));}catch(const std::exception&){refused=true;}
    require(refused&&e.version_count()==1&&read_text(live,"input.txt")=="competing writer","native external drift accepted");
    }
    Engine reopened(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {},root.reopen_child("journal-storage"),true,kind);
    require(reopened.generation()==0&&reopened.version_count()==1&&reopened.events().size()==1
        &&reopened.events().front().native&&!reopened.events().front().native->hint_available
        &&reopened.events().front().native->effects.size()==1&&read_text(live,"only-output.txt")=="ordinary-only",
        "native conversation-only evidence not durable");
    std::cout<<"PASS native absent hints/output-only, failure, unsafe type/external drift rejected; generation=0 versions=1\n";
}
void run_native_effects(JournalKind kind) {
    native_effect_case(kind);native_output_failure_cases(kind);
}
const std::vector<Path> dependency_selection{".venv/lib/pkg.bin","node_modules/pkg/index.bin"};
std::vector<Path> prepare_dependency_fixture(const Root& live) {
    write_new(live,dependency_selection[0],"base-python");
    write_new(live,dependency_selection[1],"base-node");
    write_new(live,".venv/lib/untouched.bin",std::string(64*1024,'p'));
    write_new(live,"node_modules/pkg/untouched.bin",std::string(64*1024,'n'));
    static_cast<void>(live.child("results")); // existing reviewed empty output directory
    write_new(live,"notes.txt","other protected state");
    return {dependency_selection[0],dependency_selection[1],".venv/lib/untouched.bin",
        "node_modules/pkg/untouched.bin","notes.txt"};
}
void native_dependency_isolation(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    auto inputs=prepare_dependency_fixture(live);Copier copy(true);
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        inputs,root.reopen_child("journal-storage"),false,kind);
    auto before=copy.stats.logical_bytes;
    auto a=e.fixture_begin_native(dependency_selection),b=e.fixture_begin_native(dependency_selection);
    auto staged_bytes=copy.stats.logical_bytes-before;
    require(a.fixture_staged_paths()==dependency_selection&&b.fixture_staged_paths()==dependency_selection
        &&staged_bytes==2*(std::string_view("base-python").size()+std::string_view("base-node").size()),
        "unselected native dependency bytes materialized");
    a.start(NativeCase::Dependencies);require(a.wait(),"dependency fixture child");
    require(b.fixture_read(dependency_selection[0])=="base-python"&&b.fixture_read(dependency_selection[1])=="base-node"
        &&read_text(live,dependency_selection[0])=="base-python","dependency stages leaked writes");
    auto sealed=e.fixture_seal_native(a);
    require(sealed.pending.changes.size()==2&&sealed.pending.native&&!sealed.pending.native->complete_known_base
        &&sealed.pending.native->selected_inputs==dependency_selection&&sealed.trace.incomplete
        &&sealed.ordinary==std::vector<Path>{"node_modules/pkg/generated.bin","results/calc.bin"}
        &&e.version_count()==inputs.size()+2,"native dependency effect scope");
    require(e.commit(std::move(sealed.pending),"dependency-task")==1,"dependency protected commit");
    for(const auto& path:sealed.ordinary)e.fixture_publish_native_output(a,path);
    require(read_text(live,dependency_selection[0])=="updated Python dependency by task"
        &&read_text(live,dependency_selection[1])=="updated Node dependency by descendant"
        &&b.fixture_read(dependency_selection[0])=="base-python","private dependency isolation after commit");
    b.start(NativeCase::Dependencies);require(b.wait(),"stale stage child");
    bool refused=false;try{static_cast<void>(e.fixture_seal_native(b));}catch(const std::exception&){refused=true;}
    require(refused&&e.version_count()==inputs.size()+2,"stale native stage incorrectly rebased");
    auto wrong=e.fixture_begin_native(dependency_selection);wrong.start(NativeCase::UnselectedOverwrite);
    require(wrong.wait(),"unselected write fixture");
    refused=false;try{static_cast<void>(e.fixture_seal_native(wrong));}catch(const std::exception&){refused=true;}
    require(refused&&read_text(live,"node_modules/pkg/untouched.bin")==std::string(64*1024,'n')
        &&e.version_count()==inputs.size()+2,"unselected existing dependency overwritten");
    require(e.undo(1,"owner")&&read_text(live,dependency_selection[0])=="base-python"
        &&read_text(live,dependency_selection[1])=="base-node"
        &&read_text(live,"results/calc.bin")=="ordinary calculation output"
        &&read_text(live,"node_modules/pkg/generated.bin")=="ordinary new dependency-side artifact",
        "dependency undo affected ordinary generated files");
    require(e.redo(1,"owner")&&read_text(live,".venv/lib/untouched.bin")==std::string(64*1024,'p')
        &&read_text(live,"node_modules/pkg/untouched.bin")==std::string(64*1024,'n')
        &&read_text(live,dependency_selection[0])=="updated Python dependency by task"
        &&e.version_count()==inputs.size()+2,"dependency redo or unselected files wrong");
    std::cout<<"PASS native selected dependencies isolated stages=2 selected_materialized_bytes="<<staged_bytes
        <<" untouched_dependency_bytes="<<128*1024<<" protected_delta=2 ordinary_outputs=2"
        <<" stale/unselected rejected backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")<<'\n';
}
void native_dependency_crash(JournalKind kind,Fault fault,bool drift) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));auto inputs=prepare_dependency_fixture(live);
    auto supervisor=::fork();if(supervisor<0)sysfail("fork dependency supervisor");
    if(supervisor==0) {
        try {
            Copier copy(true);
            Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                inputs,root.reopen_child("journal-storage"),false,kind);
            auto stage=e.fixture_begin_native(dependency_selection);stage.start(NativeCase::Dependencies);
            require(stage.wait(),"dependency child before publication");
            auto sealed=e.fixture_seal_native(stage);require(sealed.pending.changes.size()==2,"dependency delta before crash");
            // Explicit ordinary publication is independent; the other output
            // stays in private view for later review, never auto-promoted.
            e.fixture_publish_native_output(stage,"results/calc.bin");
            e.fixture_fault(fault);static_cast<void>(e.commit(std::move(sealed.pending),"dependency-task"));::_exit(78);
        }catch(const std::exception& e){std::cerr<<e.what()<<'\n';::_exit(79);}
    }
    int status{};while(::waitpid(supervisor,&status,0)<0){if(errno!=EINTR)sysfail("wait dependency supervisor");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"dependency fault injection missed");
    auto private_view=root.reopen_child("views").reopen_child("view-1");
    auto ordinary_before=stamp(*live.open("results/calc.bin"));
    auto private_before=stamp(*private_view.open("node_modules/pkg/generated.bin"));
    require(read_text(live,"results/calc.bin")=="ordinary calculation output"
        &&!live.open("node_modules/pkg/generated.bin")
        &&read_text(private_view,"node_modules/pkg/generated.bin")=="ordinary new dependency-side artifact",
        "ordinary publication boundary lost");
    if(fault==Fault::AfterFirstPublish)require(read_text(live,dependency_selection[0])=="updated Python dependency by task"
        &&read_text(live,dependency_selection[1])=="base-node","partial dependency publication layout");
    if(drift)overwrite(live,"node_modules/pkg/untouched.bin","external dependency change");
    Copier copy(true);
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
            {},root.reopen_child("journal-storage"),true,kind);
        if(drift){
            require(e.needs_recovery()&&!e.recover_pending()&&e.generation()==0&&e.needs_recovery()
                 &&read_text(live,dependency_selection[1])=="base-node"
                 &&read_text(live,"node_modules/pkg/untouched.bin")=="external dependency change"
                 &&stamp(*live.open("results/calc.bin"))==ordinary_before
                 &&stamp(*private_view.open("node_modules/pkg/generated.bin"))==private_before,
                 "dependency recovery ignored external unselected drift");
            std::cout<<"PASS partial native dependency recovery frozen, untouched competing file and both outputs preserved\n";return;
        }
        if(fault==Fault::AfterCommit)require(e.generation()==1&&!e.needs_recovery(),"terminal dependency receipt lost");
        else require(e.generation()==0&&e.needs_recovery()&&e.recover_pending(),"dependency partial recovery failed");
        require(e.generation()==1&&e.operation_effects(1)&&e.operation_effects(1)->selected_inputs==dependency_selection
            &&!e.operation_effects(1)->complete_known_base&&e.version_count()==inputs.size()+2
            &&read_text(live,dependency_selection[1])=="updated Node dependency by descendant",
            "dependency scope or recovered after image wrong");
        require(e.undo(1,"owner")&&read_text(live,dependency_selection[0])=="base-python"
            &&read_text(live,dependency_selection[1])=="base-node","dependency recovered undo");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
            {},root.reopen_child("journal-storage"),true,kind);
        require(e.redo(1,"owner")&&e.generation()==3&&e.version_count()==inputs.size()+2
            &&read_text(live,dependency_selection[0])=="updated Python dependency by task"
            &&read_text(live,".venv/lib/untouched.bin")==std::string(64*1024,'p')
            &&read_text(live,"node_modules/pkg/untouched.bin")==std::string(64*1024,'n')
            &&stamp(*live.open("results/calc.bin"))==ordinary_before
            &&stamp(*private_view.open("node_modules/pkg/generated.bin"))==private_before
            &&!live.open("node_modules/pkg/generated.bin"),"dependency recovery undo/redo touched ordinary or untouched file");
        std::cout<<"PASS native dependency fault="<<static_cast<int>(fault)<<" recovery/undo/redo both ordinary outputs preserved"
            <<" generation="<<e.generation()<<" versions="<<e.version_count()<<" journal_bytes="<<e.journal_bytes()
            <<" backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")<<'\n';
    }
}
void run_native_dependencies(JournalKind kind) {
    native_dependency_isolation(kind);
    native_dependency_crash(kind,Fault::AfterPrepare,false);
    native_dependency_crash(kind,Fault::AfterFirstPublish,false);
    native_dependency_crash(kind,Fault::AfterAllPublish,false);
    native_dependency_crash(kind,Fault::AfterCommit,false);
    native_dependency_crash(kind,Fault::AfterFirstPublish,true);
}
void parallel_merge_case(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    for(const auto& path:{"a.txt","b.txt","c.txt","d.txt","guard.txt","unrelated.txt"})
        write_new(live,path,std::string("old-")+path);
    Copier copy(true);
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
        {"a.txt","b.txt","c.txt","d.txt","guard.txt","unrelated.txt"},root.reopen_child("journal-storage"),false,kind);
    auto a=e.begin(Intent::Typed),b=e.begin(Intent::Typed),same=e.begin(Intent::Typed),
         dependent=e.begin(Intent::Typed),rename_cross=e.begin(Intent::Typed),unknown=e.begin(Intent::ExecNet),
         aba=e.begin(Intent::Typed),later_review=e.begin(Intent::Typed),rename_new=e.begin(Intent::Typed);
    a.replace("a.txt","actor-A");
    b.set_metadata("b.txt",0700,{1'700'012'345,456'000});
    b.replace("c.txt","actor-B");
    require(b.read("guard.txt")=="old-guard.txt","read dependency");
    same.replace("a.txt","stale same path");
    require(dependent.read("a.txt")=="old-a.txt","read set baseline");
    dependent.replace("d.txt","derived from old a");
    rename_cross.rename("d.txt","a.txt");
    unknown.replace("d.txt","unknown program read set");
    aba.create("new.txt","stale absence");
    later_review.replace("guard.txt","paused reviewed result");
    rename_new.rename("d.txt","renamed.txt");
    require(e.commit(e.seal(a),"actor-A")==1&&e.generation()==1,"first actor commit");
    auto review=e.review_rebase(b,"actor-B");
    require(review&&review->original_base()==0&&review->reviewed_generation()==1,"disjoint view review failed");
    auto op_b=e.commit_rebase(std::move(*review));
    require(op_b==2&&e.operation_origin(2)==0&&e.events().back().merged_from_base==0
        &&e.events().back().actor=="actor-B"&&e.generation()==2,"disjoint rebase not committed/provenance");
    auto mode=metadata(*live.open("b.txt"));
    require(read_text(live,"a.txt")=="actor-A"&&read_text(live,"b.txt")=="old-b.txt"
        &&mode.mode==0700&&same_time(mode.modified,{1'700'012'345,456'000})
        &&read_text(live,"c.txt")=="actor-B","independent bytes/metadata lost");
    auto before_conflict=e.version_count();
    require(!e.review_rebase(same,"same")&&!e.review_rebase(dependent,"read-dependency")
        &&!e.review_rebase(rename_cross,"rename-cross")&&!e.review_rebase(unknown,"exec-unknown")
        &&e.version_count()==before_conflict&&read_text(live,"d.txt")=="old-d.txt",
        "conflicting rebase retained new versions or overwrote");
    bool frozen=false;try{same.replace("a.txt","retry without review");}catch(const std::exception&){frozen=true;}
    require(frozen,"conflicting view not frozen");
    auto delayed=e.review_rebase(later_review,"paused");
    require(delayed.has_value(),"initial paused review should be valid");
    auto create=e.begin(Intent::Typed);create.create("new.txt","other actor");
    require(e.commit(e.seal(create,{"new.txt"}),"creator").has_value(),"create for ABA");
    auto remove=e.begin(Intent::Typed);remove.erase("new.txt");
    require(e.commit(e.seal(remove),"remover").has_value(),"delete for ABA");
    require(!e.review_rebase(aba,"stale-absence",{"new.txt"})&&!live.open("new.txt"),
        "missing->create->delete ABA not fenced");
    require(!e.commit_rebase(std::move(*delayed))&&read_text(live,"guard.txt")=="old-guard.txt",
        "stale reviewed generation auto-rebased");
    auto rename_review=e.review_rebase(rename_new,"rename-to-new");
    require(rename_review&&e.commit_rebase(std::move(*rename_review)).has_value()
        &&!live.open("d.txt")&&read_text(live,"renamed.txt")=="old-d.txt","protected rename to absent lost endpoint");
    require(e.undo(1,"owner")&&read_text(live,"a.txt")=="old-a.txt"
        &&read_text(live,"c.txt")=="actor-B"&&metadata(*live.open("b.txt"))==mode,
        "undo old disjoint operation damaged newer actor");
    require(e.redo(1,"owner")&&read_text(live,"a.txt")=="actor-A","old redo");
    auto later=e.begin(Intent::Typed);later.replace("a.txt","newer actor A");
    require(e.commit(e.seal(later),"later").has_value()&&!e.undo(1,"owner")
        &&read_text(live,"a.txt")=="newer actor A","old undo overwrote newer same path");
    // An external writer outside the declared read/write set but within
    // known protected heads invalidates an otherwise valid review.
    auto pending=e.begin(Intent::Typed);pending.replace("guard.txt","no external overwrite");
    auto adv=e.begin(Intent::Typed);adv.replace("c.txt","advancing generation");
    require(e.commit(e.seal(adv),"advance").has_value(),"advance for external drift");
    auto ext=e.review_rebase(pending,"external-drift");
    require(ext.has_value(),"external-drift initial review");
    overwrite(live,"unrelated.txt","unknown competing writer");
    require(!e.commit_rebase(std::move(*ext))&&read_text(live,"guard.txt")=="old-guard.txt"
        &&read_text(live,"unrelated.txt")=="unknown competing writer","external drift overwritten");
    std::cout<<"PASS reviewed disjoint merge + metadata; same/read/rename/ABA/stale/exec/external conflicts; older undo/redo safe "
        <<"backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")<<" generation="<<e.generation()
        <<" events="<<e.events().size()<<" journal_bytes="<<e.journal_bytes()<<'\n';
}
void rebase_restart_case(JournalKind kind,bool drift) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    for(const auto& path:{"a.txt","b.txt","c.txt","guard.txt"})write_new(live,path,std::string("old-")+path);
    auto child=::fork();if(child<0)sysfail("fork reviewed merge");
    if(child==0) {
        try {
            Copier copy(true);
            Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                {"a.txt","b.txt","c.txt","guard.txt"},root.reopen_child("journal-storage"),false,kind);
            write_new(e.live(),"producer.txt","one run");
            auto a=e.begin(Intent::Typed),b=e.begin(Intent::Typed);
            a.replace("a.txt","actor-A");b.replace("b.txt","actor-B1");b.replace("c.txt","actor-B2");
            require(b.read("guard.txt")=="old-guard.txt","guard dependency");
            require(e.commit(e.seal(a),"actor-A")==1,"first commit before crash");
            auto r=e.review_rebase(b,"actor-B");require(r.has_value(),"review before crash");
            e.fixture_fault(Fault::AfterFirstPublish);
            static_cast<void>(e.commit_rebase(std::move(*r)));::_exit(78);
        }catch(const std::exception& e){std::cerr<<e.what()<<'\n';::_exit(79);}
    }
    int status{};
    while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait rebase");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"merge crash boundary missed");
    require(read_text(live,"a.txt")=="actor-A"&&read_text(live,"b.txt")=="actor-B1"
        &&read_text(live,"c.txt")=="old-c.txt","partial merge fixture");
    if(drift)overwrite(live,"guard.txt","changed dependency after crash");
    Copier copy(true);
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
            {},root.reopen_child("journal-storage"),true,kind);
        require(e.needs_recovery()&&e.generation()==1,"merge witness not replayed");
        if(drift) {
            require(!e.recover_pending()&&e.generation()==1&&e.needs_recovery()
                &&read_text(live,"c.txt")=="old-c.txt"&&read_text(live,"guard.txt")=="changed dependency after crash",
                "partial merge ignored read dependency");
            std::cout<<"PASS restart rebase dependency drift froze without further publication\n";return;
        }
        require(e.recover_pending()&&e.generation()==2&&e.operation_origin(2)==0
            &&e.events().back().actor=="actor-B"&&e.events().back().merged_from_base==0
            &&read_text(live,"c.txt")=="actor-B2","restart recovered reviewed merge differently");
        require(e.undo(1,"owner")&&read_text(live,"a.txt")=="old-a.txt"
            &&read_text(live,"b.txt")=="actor-B1"&&read_text(live,"c.txt")=="actor-B2",
            "old actor undo damaged recovered merged actor");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
            {},root.reopen_child("journal-storage"),true,kind);
        require(e.operation_origin(2)==0&&e.redo(1,"owner")&&e.generation()==4
            &&read_text(live,"a.txt")=="actor-A"&&read_text(live,"b.txt")=="actor-B1"
            &&read_text(live,"producer.txt")=="one run","rebase provenance/redo lost across restart");
        std::cout<<"PASS restart reviewed rebase + undo/redo, preserved producer and actor results "
            <<"backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")<<" generation="<<e.generation()<<'\n';
    }
}
void run_parallel_merge(JournalKind kind) {
    parallel_merge_case(kind);rebase_restart_case(kind,false);rebase_restart_case(kind,true);
}
void crash_recovery_case(Fault point, std::string_view corruption,JournalKind kind) {
    Fixture fixture;
    auto root=fixture.get();
    auto live=root.child("live");
    static_cast<void>(root.child("views"));
    static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    write_new(live,"a.txt","before-a");
    write_new(live,"b.txt","before-b");
    write_new(live,"c.txt","before-c");
    write_new(live,"d.txt","before-d");
    const auto original_a=metadata(*live.open("a.txt"));
    const auto expected_a_inode=stamp(*live.open("a.txt")).ino;
    pid_t child=::fork();
    if(child<0) sysfail("fork fixture producer");
    if(child==0) {
        try {
            Copier copy(true);
            Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                {"a.txt","b.txt","c.txt","d.txt"},root.reopen_child("journal-storage"),false,kind);
            // The only producer invocation. This ordinary generated product
            // witnesses that recovery and Undo/Redo do not invoke it again.
            write_new(engine.live(),"producer-count.txt","one invocation");
            auto view=engine.begin(Intent::Typed);
            view.replace("a.txt","after-a");
            view.erase("b.txt");
            view.rename("c.txt","d.txt");
            auto pending=engine.seal(view);
            require(pending.changes.size()==4,"crash fixture delta");
            engine.fixture_fault(point);
            static_cast<void>(engine.commit(std::move(pending),"executor-crash"));
            ::_exit(78); // must have hit designated crash point instead
        } catch(const std::exception& e) {
            std::cerr<<"child fixture failure: "<<e.what()<<'\n'; ::_exit(79);
        }
    }
    int status{};
    while(::waitpid(child,&status,0)<0) { if(errno!=EINTR) sysfail("waitpid"); }
    require(WIFEXITED(status) && WEXITSTATUS(status)==77,"fault injection did not terminate at designated boundary");
    if(point==Fault::AfterPrepare || point==Fault::BeforeSqliteCommit) {
        require(stamp(*live.open("a.txt")).ino==expected_a_inode && read_text(live,"a.txt")=="before-a"
            && read_text(live,"b.txt")=="before-b","prepare mutated live bytes");
    }
    if(point==Fault::AfterFirstPublish) require(read_text(live,"a.txt")=="after-a"
        && read_text(live,"b.txt")=="before-b","partial receipt layout");
    if(point==Fault::AfterSecondPublish) require(read_text(live,"a.txt")=="after-a"
        && !live.open("b.txt") && read_text(live,"c.txt")=="before-c","deletion receipt layout");
    if(corruption=="competing_before") overwrite(live,"c.txt","external competitor");
    if(corruption=="missing_delete") live.erase("b.txt");
    if(corruption=="competing_after") {
        // Bytes and ordinary metadata match staged after-image, but this
        // is a different inode; not evidence of our earlier publication.
        auto post=metadata(*live.open("a.txt"));
        auto prior_inode=stamp(*live.open("a.txt")).ino;
        write_new(live,"competitor.txt","after-a");
        { auto f=live.open("competitor.txt",true);apply_metadata(*f,post); checked(::fsync(f->get()),"sync competitor"); }
        live.rename_file("competitor.txt","a.txt");
        require(stamp(*live.open("a.txt")).ino!=prior_inode,"competitor must have independent inode");
    }
    if(corruption=="torn_log" || corruption=="bad_crc") {
        auto store=root.reopen_child("journal-storage");
        if(kind==JournalKind::Binary) {
            auto f=store.open("journal",true);require(f.has_value(),"fault journal missing");
            if(corruption=="torn_log") {
                require(::lseek(f->get(),0,SEEK_END)>=0,"seek journal tail");
                write_all(*f,"x",1);
            } else {
                char value{};require(read_at(*f,&value,1,24)==1,"read CRC test byte");
                value^=1;require(::pwrite(f->get(),&value,1,24)==1,"mutate CRC test byte");
            }
            checked(::fsync(f->get()),"sync fixture journal damage");
        } else {
#ifdef WTE_WITH_SQLITE
            // Structurally valid DB with a missing/corrupted application
            // frame, not a fake claim of physically torn SQLite pages.
            Db sabotage(store);
            sabotage.exec("PRAGMA synchronous=FULL");
            if(corruption=="torn_log") sabotage.exec("DELETE FROM frames WHERE seq=(SELECT max(seq) FROM frames)");
            else sabotage.exec("UPDATE frames SET payload=zeroblob(length(payload)) WHERE seq=1");
#else
            throw std::runtime_error("SQLite unavailable");
#endif
        }
    }
    Copier copy(true);
    auto reopen=[&] {
        return Engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                      {},root.reopen_child("journal-storage"),true,kind);
    };
    if(corruption=="torn_log" || corruption=="bad_crc") {
        bool refused=false;
        try { static_cast<void>(reopen()); } catch(const std::exception&) { refused=true; }
        require(refused && read_text(live,"b.txt")=="before-b","damaged journal did not fail closed");
        std::cout<<"PASS recovery "<<corruption<<": journal rejected before mutation\n";
        return;
    }
    {
        auto engine=reopen();
        if(point==Fault::BeforeSqliteCommit) {
            require(engine.generation()==0&&!engine.needs_recovery()
                && read_text(live,"a.txt")=="before-a"&&read_text(live,"b.txt")=="before-b",
                "uncommitted sqlite frame appeared durable");
            auto view=engine.begin(Intent::Typed);view.replace("d.txt","new independent operation");
            require(engine.commit(engine.seal(view),"executor-after-abort").has_value()&&engine.generation()==1
                &&read_text(live,"a.txt")=="before-a"&&read_text(live,"d.txt")=="new independent operation",
                "fresh action after abandoned sqlite intent failed");
            std::cout<<"PASS SQLite uncommitted WAL transaction discarded, no original producer replay\n";
            return;
        }
        if(corruption!="") {
            require(engine.needs_recovery() && engine.generation()==0,"conflicted transaction incorrectly committed");
            require(!engine.recover_pending() && engine.needs_recovery() && engine.generation()==0,
                    "unproven partial transaction recovered");
            require(read_text(live,"d.txt")=="before-d"
                && (corruption=="missing_delete"?!live.open("b.txt"):read_text(live,"b.txt")=="before-b")
                && (corruption=="competing_before"?read_text(live,"c.txt")=="external competitor":read_text(live,"c.txt")=="before-c"),
                "partial conflict caused another write");
            std::cout<<"PASS recovery "<<corruption<<": no overwrite, stopped pending\n";
            return;
        }
        if(point==Fault::AfterCommit)
            require(engine.generation()==1 && !engine.needs_recovery(),"durable terminal record did not replay");
        else
            require(engine.generation()==0 && engine.needs_recovery() && engine.recover_pending(),
                    "explicit recovery did not finish exact saved deltas");
        require(engine.generation()==1 && !engine.needs_recovery()
            && read_text(live,"a.txt")=="after-a" && !live.open("b.txt") && !live.open("c.txt")
            && read_text(live,"d.txt")=="before-c","recovered after image differs");
        require(engine.events().back().state=="committed" && engine.events().back().operation==1,
            "terminal original operation identity lost");
        // Log-backed original ID now supports exact Undo after child death.
        require(engine.undo(1,"owner-undo") && engine.generation()==2
            && read_text(live,"a.txt")=="before-a" && metadata(*live.open("a.txt"))==original_a
            && read_text(live,"b.txt")=="before-b" && read_text(live,"c.txt")=="before-c"
            && read_text(live,"d.txt")=="before-d","durable undo differs");
    }
    {
        auto engine=reopen(); // fresh reconstruction of undo + original
        require(engine.generation()==2 && !engine.needs_recovery() && engine.redo(1,"owner-redo"),
            "persisted original/undo relationship not replayed");
        require(engine.generation()==3 && engine.events().back().reversal_of==1
            && read_text(live,"a.txt")=="after-a" && !live.open("b.txt") && !live.open("c.txt")
            && read_text(live,"d.txt")=="before-c" && read_text(live,"producer-count.txt")=="one invocation",
            "durable redo differed or touched ordinary product");
        std::cout<<"PASS recovery backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")<<" fault="<<static_cast<int>(point)
                 <<" generation="<<engine.generation()<<" events="<<engine.events().size()
                 <<" journal_bytes="<<engine.journal_bytes()<<" journal_file_bytes="<<engine.journal_file_bytes()
                 <<" reopened_versions="<<engine.version_count()<<'\n';
    }
}
void reversal_crash_case(bool redo,JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    write_new(live,"a.txt","before-a");write_new(live,"b.txt","before-b");
    auto child=::fork();if(child<0) sysfail("fork reversal");
    if(child==0) {
        try {
            Copier copy(true);
            Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                {"a.txt","b.txt"},root.reopen_child("journal-storage"),false,kind);
            auto v=engine.begin(Intent::Typed);v.replace("a.txt","after-a");v.erase("b.txt");
            require(engine.commit(engine.seal(v),"executor").value_or(0)==1,"original commit");
            if(redo) require(engine.undo(1,"owner"),"initial undo");
            engine.fixture_fault(Fault::AfterFirstPublish);
            if(redo) static_cast<void>(engine.redo(1,"owner"));else static_cast<void>(engine.undo(1,"owner"));
            ::_exit(78);
        }catch(const std::exception& e){std::cerr<<e.what()<<'\n';::_exit(79);}
    }
    int status{};
    while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait reversal");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"reversal fault missed");
    Copier copy(true);
    Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,
                  {},root.reopen_child("journal-storage"),true,kind);
    require(engine.needs_recovery()&&engine.recover_pending()&&engine.events().back().reversal_of==1,
            "reversal intent did not recover");
    require(redo?(read_text(live,"a.txt")=="after-a"&&!live.open("b.txt"))
                :(read_text(live,"a.txt")=="before-a"&&read_text(live,"b.txt")=="before-b"),
             "recovered reversal images differ");
    require(redo?engine.undo(1,"owner"):engine.redo(1,"owner"),"reversal relationship not restored");
    require(engine.version_count()==3&&copy.stats.logical_bytes>0,"reversal must reuse existing versions");
    // A resumed engine may now start a new logical view, and must allocate
    // new safe private IDs without colliding with old fixture files.
    auto v=engine.begin(Intent::Typed);
    v.replace("a.txt","new committed branch");
    require(engine.commit(engine.seal(v),"executor-next").has_value()&&engine.version_count()==4,
            "reopened journal failed to allocate fresh version");
    std::cout<<"PASS recovery crash_during_"<<(redo?"redo":"undo")
             <<": original link retained, new operation after restart\n";
}
void conversation_only_reopen_case(JournalKind kind) {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    write_new(live,"a.txt","unchanged");
    Copier copy(true);
    {
        Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
            copy,{"a.txt"},root.reopen_child("journal-storage"),false,kind);
        auto v=engine.begin(Intent::ExecNet);v.create("ordinary.txt","ordinary");
        require(!engine.commit(engine.seal(v),"output-only")&&engine.generation()==0
            &&engine.version_count()==1,"output-only incorrectly generated version");
        engine.ordinary_output(v,"ordinary.txt");
    }
    {
        Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
            copy,{},root.reopen_child("journal-storage"),true,kind);
        require(engine.generation()==0&&engine.version_count()==1&&engine.events().size()==1
            &&engine.events().front().state=="conversation_only"&&engine.events().front().operation==1
            &&read_text(live,"ordinary.txt")=="ordinary","conversation-only event not durable");
        auto v=engine.begin(Intent::Typed);v.replace("a.txt","next real action");
        require(engine.commit(engine.seal(v),"executor").value_or(0)==2&&engine.generation()==1
            &&engine.version_count()==2,"next operation after non-generating event");
    }
    std::cout<<"PASS durable conversation-only event, no filesystem version or generation; next ID=2\n";
}
void run_recovery(JournalKind kind=JournalKind::Binary) {
    auto start=std::chrono::steady_clock::now();
    crash_recovery_case(Fault::AfterPrepare,"",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"",kind);
    crash_recovery_case(Fault::AfterSecondPublish,"",kind);
    crash_recovery_case(Fault::AfterAllPublish,"",kind);
    crash_recovery_case(Fault::AfterCommit,"",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"competing_before",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"missing_delete",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"competing_after",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"torn_log",kind);
    crash_recovery_case(Fault::AfterFirstPublish,"bad_crc",kind);
    reversal_crash_case(false,kind);
    reversal_crash_case(true,kind);
    auto took=std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now()-start).count();
    std::cout<<"12 shared recovery cases backend="<<(kind==JournalKind::Sqlite?"sqlite":"binary")
             <<" elapsed_ms="<<took<<'\n';
    conversation_only_reopen_case(kind);
}
#ifdef WTE_WITH_SQLITE
host::Id typed_fixture_id(char c){return host_unhex<16>(std::string(32,c));}
host::Digest typed_fixture_digest(std::string_view v){return host_unhex<32>(sha256_bytes(v));}
host::Binding typed_fixture_binding(){return {host::Subject::Study,typed_fixture_id('1'),typed_fixture_id('2'),typed_fixture_id('3'),typed_fixture_id('4'),typed_fixture_id('5'),typed_fixture_id('6'),7,8,9};}
host::Approval typed_fixture_approve(const host::Preview& p){return {p.request.binding,p.request.request_id,p.review_id,p.exact_review_digest,100,true};}
host::Binding fixture_fresh_recovery_owner(const HostRequest& original,char lease,U64 increment=1){
    auto current=host_origin_binding(original);current.actor=typed_fixture_id('e');current.session=typed_fixture_id('f');current.lease=typed_fixture_id(lease);current.writer_epoch+=increment;return current;
}
host::Approval fixture_approve_recovery(const Engine::ReviewedHostRecovery& token,const host::Binding& owner){
    const auto& a=token.preview();return {owner,host_unhex<16>(a.request_id),host_unhex<16>(a.review_id),host_unhex<32>(a.review_digest),100,true};
}
Engine::RecoveryResult fixture_owner_resume(Engine& e,const HostIndexEntry& pending,const host::Guard& guard){
    auto owner=fixture_fresh_recovery_owner(pending.request,'a');FixtureEngineOperationPort port(e,owner);auto token=port.fixture_prepare_recovery(host_unhex<16>(pending.request.request_id),pending.operation,guard);
    auto approval=fixture_approve_recovery(token,owner);return port.fixture_apply_recovery(std::move(token),approval,guard,[]{return U64{10};});
}
void sqlite_typed_view_bridge_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    for(const auto& p:{"source",".venv/dep",".venv/fixed",".venv/remove","lock.yml"})write_new(live,p,"before");
    write_new(live,"ordinary","ordinary existing output");Copier copy(true);auto guard=[](){return true;};auto now=[](){return U64{10};};
    auto a=typed_fixture_binding(),b=a;b.actor=typed_fixture_id('7');b.session=typed_fixture_id('8');b.lease=typed_fixture_id('9');++b.writer_epoch;
    std::vector<Path> selected{".venv/dep",".venv/fixed",".venv/remove","lock.yml"};auto old_compat=typed_fixture_digest("old environment"),new_compat=typed_fixture_digest("new environment");
    host::Receipt joint{},noop{},undo{},redo{};host::PrivateViewPin original_pin;U64 copies=0,versions=0;
    auto reject=[&](auto&& call){bool denied=false;try{call();}catch(const std::exception&){denied=true;}require(denied,"unverified typed view accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source",".venv/dep",".venv/fixed",".venv/remove","lock.yml"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        FixtureEngineOperationPort pa(e,a),pb(e,b);host::Bridge ba(pa),bb(pb);
        auto materialized_before=e.view_stats().copyup_bytes;auto copied_before=copy.stats.logical_bytes;
        original_pin=pa.fixture_open_view(selected,old_compat,guard);auto independent=pb.fixture_open_view(selected,old_compat,guard);
        require(original_pin.view!=independent.view&&original_pin.base_root==independent.base_root&&original_pin.dependency==independent.dependency&&
            e.view_stats().copyup_bytes==materialized_before&&copy.stats.logical_bytes==copied_before,"typed views duplicated lower or identity mismatched");
        require(pb.fixture_view_read(independent,".venv/dep",guard)=="before"&&e.view_stats().copyup_bytes==materialized_before,"read copied dependency lower");
        reject([&]{static_cast<void>(pb.fixture_view_read(original_pin,"source",guard));});
        auto wrong_pin=original_pin;wrong_pin.dependency.closure=typed_fixture_digest("invented root");reject([&]{static_cast<void>(pa.fixture_view_read(wrong_pin,"source",guard));});
        auto mutate=[&](std::string path,char stage,std::string value){auto blob=pa.fixture_stage(typed_fixture_id(stage),std::move(value));pa.fixture_view_mutate(original_pin,{host::TypedAction::Replace,std::move(path),typed_fixture_digest("before"),blob},guard);};
        mutate("source",'a',"after source");mutate(".venv/dep",'b',"after dep");mutate("lock.yml",'c',"after lock");
        pa.fixture_view_mutate(original_pin,{host::TypedAction::Delete,".venv/remove",typed_fixture_digest("before"),{}},guard);
        auto output=pa.fixture_stage(typed_fixture_id('d'),"private generated output");pa.fixture_view_ordinary_output(original_pin,"private-generated",output,guard);
        require(pa.fixture_view_read(original_pin,".venv/dep",guard)=="after dep"&&pb.fixture_view_read(independent,".venv/dep",guard)=="before"&&read_text(live,".venv/dep")=="before","private view leaked mutation");
        copies=e.view_stats().copyup_bytes-materialized_before;require(copies==18,"unexpected private dependency materialization");
        auto sealed=pa.fixture_seal_view(original_pin,new_compat,guard);require(sealed.view==original_pin,"sealed actual view pin changed");
        auto fake=sealed;fake.sealed_effect=typed_fixture_digest("forged seal");host::Request forged{a,typed_fixture_id('a'),e.generation(),fake};reject([&]{static_cast<void>(ba.prepare(forged,guard));});
        fake=sealed;fake.view.dependency.manifest=typed_fixture_id('f');forged.intent=fake;reject([&]{static_cast<void>(ba.prepare(forged,guard));});
        host::Request cross{b,typed_fixture_id('e'),e.generation(),sealed};reject([&]{static_cast<void>(bb.prepare(cross,guard));});
        host::Request publish{a,typed_fixture_id('a'),e.generation(),sealed};auto preview=ba.prepare(publish,guard);auto dep=preview.preview().dependency;
        require(dep&&dep->before==original_pin.dependency&&dep->after!=dep->before&&dep->after.compatibility==new_compat&&preview.preview().changes.size()==4,"actual sealed dependency transition missing");
        auto approval=typed_fixture_approve(preview.preview());joint=ba.apply(std::move(preview),approval,guard,now);
        require(joint.outcome==host::Outcome::Committed&&joint.journal_operation==1&&joint.current_generation==1&&joint.dependency==dep&&read_text(live,"source")=="after source"&&read_text(live,".venv/dep")=="after dep"&&
            !live.open(".venv/remove")&&!live.open("private-generated")&&read_text(live,"ordinary")=="ordinary existing output","joint view publication or ordinary output scope differs");
        require(pb.fixture_view_read(independent,".venv/dep",guard)=="before"&&pb.fixture_view_read(independent,".venv/remove",guard)=="before","old view lower identity changed");
        reject([&]{static_cast<void>(pb.fixture_seal_view(independent,old_compat,guard));});
        reject([&]{static_cast<void>(ba.prepare(publish,guard));});
        versions=e.version_count();auto reuse=pb.fixture_open_view(selected,new_compat,guard);require(reuse.dependency==dep->after&&reuse.base_root!=original_pin.base_root&&
            pb.fixture_view_read(reuse,".venv/fixed",guard)=="before"&&e.view_stats().copyup_bytes-materialized_before==copies,"post-deletion tombstone manifest or shared lower differs");
        auto checkpoint=pb.fixture_seal_view(reuse,new_compat,guard);host::Request no_effect{b,typed_fixture_id('b'),e.generation(),checkpoint};auto pp=bb.prepare(no_effect,guard);require(pp.preview().verified_no_file_effect&&!pp.preview().dependency&&pp.preview().changes.empty(),"unchanged dependency reuse fabricated transition");
        auto approved=typed_fixture_approve(pp.preview());noop=bb.apply(std::move(pp),approved,guard,now);
        require(noop.outcome==host::Outcome::NoFileEffect&&noop.current_generation==1&&e.generation()==1&&e.version_count()==versions,"read-only reuse created file generation/version");
        std::cout<<"PASS actual two typed view pins share immutable roots (zero open/read copy), private edits copy-up "<<copies<<" bytes; exact joint manifest transition and no-effect reuse, stale/foreign/forged seal rejected, ordinary output not published\n";
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,b);host::Bridge bridge(port);auto found=bridge.inspect(b,joint.request_id,guard);auto checkpoint=bridge.inspect(b,noop.request_id,guard);
        require(found&&found->dependency==joint.dependency&&found->changes==joint.changes&&found->binding==a&&checkpoint&&checkpoint->outcome==host::Outcome::NoFileEffect,"actual schema3 view receipt lost on reopen");
        host::Request revert{b,typed_fixture_id('c'),e.generation(),host::Reverse{host::ReverseDirection::Undo,joint.request_id,*joint.journal_operation}};
        auto preview=bridge.prepare(revert,guard);require(preview.preview().dependency&&preview.preview().dependency->before==joint.dependency->after&&preview.preview().dependency->after==joint.dependency->before,"actual reverse manifest mismatch");
        auto approval=typed_fixture_approve(preview.preview());undo=bridge.apply(std::move(preview),approval,guard,now);
        require(undo.outcome==host::Outcome::Committed&&undo.reverses==joint.journal_operation&&e.generation()==2&&read_text(live,"source")=="before"&&read_text(live,".venv/dep")=="before"&&read_text(live,".venv/remove")=="before"&&read_text(live,"lock.yml")=="before"&&e.version_count()==versions,"actual view bridge undo gave mixed dependency state");
        auto restored=port.fixture_open_view(selected,old_compat,guard);require(restored.dependency==original_pin.dependency,"restored manifest identity not original");
        host::Request forward{b,typed_fixture_id('d'),e.generation(),host::Reverse{host::ReverseDirection::Redo,joint.request_id,*joint.journal_operation}};
        auto pp=bridge.prepare(forward,guard);auto approved=typed_fixture_approve(pp.preview());redo=bridge.apply(std::move(pp),approved,guard,now);
        require(redo.outcome==host::Outcome::Committed&&redo.dependency==joint.dependency&&e.generation()==3&&read_text(live,"source")=="after source"&&read_text(live,"lock.yml")=="after lock"&&!live.open(".venv/remove")&&!live.open("private-generated")&&read_text(live,"ordinary")=="ordinary existing output"&&e.version_count()==versions,"actual view bridge redo mixed or output changed");
        auto fresh=port.fixture_open_view(selected,new_compat,guard);require(fresh.dependency==joint.dependency->after,"redo selected manifest identity changed");
        Db check(root.reopen_child("journal-storage"),true);require(check.scalar("SELECT count(*) FROM host_requests")==4&&check.scalar("SELECT count(*) FROM frames")==8,"typed view split durable transaction");
        std::cout<<"PASS reopened actual Bridge Undo/Redo exact original/forward manifest IDs and paths; no package rerun or new version bytes, single original journal\n";
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,a);host::Bridge bridge(port);auto old=bridge.inspect(a,undo.request_id,guard),forward=bridge.inspect(a,redo.request_id,guard);
        require(old&&forward&&old->dependency==undo.dependency&&forward->dependency==redo.dependency&&old->changes==undo.changes&&forward->changes==redo.changes,"mixed schema3/schema2 manifest history projection changed");
    }
}
void sqlite_typed_view_read_scope_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source","before");write_new(live,".venv/dep","read-only dep");write_new(live,"ordinary","ordinary");Copier copy(true);auto binding=typed_fixture_binding();auto guard=[](){return true;};auto now=[](){return U64{10};};host::Receipt source{};
    const std::vector<Path> selected{".venv/dep"};auto compat=typed_fixture_digest("same environment");
    auto reject=[&](auto&& call){bool denied=false;try{call();}catch(const std::exception&){denied=true;}require(denied,"unverified read-only view accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source",".venv/dep"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,binding);host::Bridge bridge(port);auto pin=port.fixture_open_view(selected,compat,guard);require(port.fixture_view_read(pin,".venv/dep",guard)=="read-only dep","read-only pin bytes");
        auto stage=port.fixture_stage(typed_fixture_id('a'),"after source");port.fixture_view_mutate(pin,{host::TypedAction::Replace,"source",typed_fixture_digest("before"),stage},guard);
        auto seal=port.fixture_seal_view(pin,compat,guard);host::Request request{binding,typed_fixture_id('a'),e.generation(),seal};auto preview=bridge.prepare(request,guard);require(!preview.preview().dependency&&preview.preview().changes.size()==1,"read-only reuse fabricated transition");
        auto approved=typed_fixture_approve(preview.preview());source=bridge.apply(std::move(preview),approved,guard,now);require(source.outcome==host::Outcome::Committed&&!source.dependency,"source-only view failed");
        auto bad=port.fixture_open_view(selected,compat,guard);reject([&]{static_cast<void>(port.fixture_seal_view(bad,typed_fixture_digest("unproved compatibility change"),guard));});
        auto later=e.begin(Intent::Typed);later.replace(".venv/dep","external newer dep");auto id=e.commit(e.seal(later),"later actor").value();require(e.undo(id,"later actor")&&read_text(live,".venv/dep")=="read-only dep","read-only dependency ABA setup");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,binding);host::Bridge bridge(port);auto receipt=bridge.inspect(binding,source.request_id,guard);require(receipt&&!receipt->dependency&&receipt->changes==source.changes,"source-only view receipt fabricated transition");
        host::Request undo{binding,typed_fixture_id('b'),e.generation(),host::Reverse{host::ReverseDirection::Undo,source.request_id,*source.journal_operation}};reject([&]{static_cast<void>(bridge.prepare(undo,guard));});
        require(read_text(live,"source")=="after source"&&read_text(live,"ordinary")=="ordinary","read-scope dependency conflict changed source");
        std::cout<<"PASS source-only view persisted exact read dependency witness without transition; compatibility-only changes refused, reopened selected-dependency ABA blocks old Undo\n";
    }
}
void sqlite_typed_host_driver_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source","before source");write_new(live,"old-result","ordinary existing bytes");write_new(live,"keep-output","ordinary keep");
    Copier copy(true);auto guard=[](){return true;};auto now=[](){return U64{10};};auto binding=typed_fixture_binding();host::Receipt written{},deleted{},checkpoint{},reverted{},forward{};
    auto refused=[&](auto&& call){bool denied=false;try{call();}catch(const std::exception&){denied=true;}require(denied,"invalid actual typed driver request accepted");};
    {
        Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        FixtureEngineOperationPort port(engine,binding);host::Bridge bridge(port);auto blob=port.fixture_stage(typed_fixture_id('a'),"after source");
        host::Request write{binding,typed_fixture_id('b'),0,host::TypedFile{host::TypedAction::Replace,"source",typed_fixture_digest("before source"),blob}};
        auto wrong=write;std::get<host::TypedFile>(wrong.intent).relative_path="../source";refused([&]{static_cast<void>(bridge.prepare(wrong,guard));});
        wrong=write;std::get<host::TypedFile>(wrong.intent).expected_before=typed_fixture_digest("wrong prior");refused([&]{static_cast<void>(bridge.prepare(wrong,guard));});
        wrong=write;std::get<host::TypedFile>(wrong.intent).after->sha256=typed_fixture_digest("wrong staged bytes");refused([&]{static_cast<void>(bridge.prepare(wrong,guard));});
        wrong=write;wrong.binding.workspace=typed_fixture_id('f');refused([&]{static_cast<void>(bridge.prepare(wrong,guard));});
        auto denied_preview=bridge.prepare(write,guard);auto denial=typed_fixture_approve(denied_preview.preview());denial.exact_review_digest=typed_fixture_digest("wrong reviewed change");
        auto denied=bridge.apply(std::move(denied_preview),denial,guard,now);require(denied.outcome==host::Outcome::Denied&&engine.generation()==0&&read_text(live,"source")=="before source"&&!bridge.inspect(binding,write.request_id,guard),"review denial changed authority or file");
        write.request_id=typed_fixture_id('c');auto preview=bridge.prepare(write,guard);auto expected=preview.preview().changes;
        require(expected.size()==1&&expected[0].before&&expected[0].after&&expected[0].before->sha256==typed_fixture_digest("before source")&&expected[0].after->sha256==blob.sha256&&expected[0].before_revision==0,"driver preview not actual sealed prior/after");
        auto approval=typed_fixture_approve(preview.preview());written=bridge.apply(std::move(preview),approval,guard,now);
        require(written.outcome==host::Outcome::Committed&&written.journal_operation==1&&written.current_generation==1&&written.changes==expected&&read_text(live,"source")=="after source","actual typed Bridge write failed");
        refused([&]{static_cast<void>(bridge.apply(std::move(preview),approval,guard,now));});
        std::cout<<"PASS real Bridge -> typed review -> Engine/SQLite edit; actual exact refs, stage/scope/digest/approval denials and one use\n";
        host::Request del{binding,typed_fixture_id('d'),1,host::TypedFile{host::TypedAction::Delete,"old-result",typed_fixture_digest("ordinary existing bytes"),{}}};
        auto prepared=bridge.prepare(del,guard);require(prepared.preview().changes.size()==1&&prepared.preview().changes.front().before&&!prepared.preview().changes.front().after,"actual existing delete preview absent prior");
        auto approved=typed_fixture_approve(prepared.preview());port.fixture_drop_next_reply();auto unknown=bridge.apply(std::move(prepared),approved,guard,now);
        require(unknown.outcome==host::Outcome::TransportUnknown&&!unknown.current_generation&&!unknown.journal_operation&&!live.open("old-result"),"lost actual commit reply faked state");
        auto found=bridge.inspect(binding,del.request_id,guard);require(found&&found->outcome==host::Outcome::Committed&&found->journal_operation==2&&found->changes.size()==1&&!found->changes.front().after,"actual lost delete receipt missing");deleted=*found;
        refused([&]{static_cast<void>(bridge.apply(std::move(prepared),approved,guard,now));});
        auto no_effect_blob=port.fixture_stage(typed_fixture_id('e'),"ordinary keep");host::Request no_effect{binding,typed_fixture_id('f'),engine.generation(),host::TypedFile{host::TypedAction::Replace,"keep-output",typed_fixture_digest("ordinary keep"),no_effect_blob}};
        auto count=engine.version_count();auto no_effect_preview=bridge.prepare(no_effect,guard);require(no_effect_preview.preview().verified_no_file_effect&&no_effect_preview.preview().changes.empty(),"actual explicit no-effect preview differs");
        auto no_effect_approved=typed_fixture_approve(no_effect_preview.preview());checkpoint=bridge.apply(std::move(no_effect_preview),no_effect_approved,guard,now);
        require(checkpoint.outcome==host::Outcome::NoFileEffect&&checkpoint.current_generation==2&&engine.generation()==2&&engine.version_count()==count&&read_text(live,"keep-output")=="ordinary keep","real checkpoint version/generation changed");
        host::PrivateViewPin view{typed_fixture_id('1'),typed_fixture_id('2'),engine.generation(),{typed_fixture_id('3'),typed_fixture_digest("compat"),typed_fixture_digest("closure")},host::ViewMode::TypedLogical};
        host::Request unbound{binding,typed_fixture_id('9'),engine.generation(),host::PublishView{view,typed_fixture_digest("sealed")}};refused([&]{static_cast<void>(bridge.prepare(unbound,guard));});
        std::cout<<"PASS actual PreparedExisting delete + lost reply -> unknown -> authoritative inspect; no-effect ordinary checkpoint, unbound view held\n";
    }
    {
        Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto current=binding;current.actor=typed_fixture_id('7');current.session=typed_fixture_id('8');current.lease=typed_fixture_id('9');++current.writer_epoch;
        FixtureEngineOperationPort port(engine,current);host::Bridge bridge(port);auto found=bridge.inspect(current,deleted.request_id,guard);
        require(found&&found->binding==binding&&found->journal_operation==deleted.journal_operation&&found->changes==deleted.changes,"actual reopened history projection differs or origin replaced");
        auto old=bridge.inspect(current,written.request_id,guard);auto no_effect=bridge.inspect(current,checkpoint.request_id,guard);require(old&&old->changes==written.changes&&no_effect&&no_effect->outcome==host::Outcome::NoFileEffect,"reopened source/checkpoint receipt lost");
        auto duplicate=host::Request{current,deleted.request_id,engine.generation(),host::TypedFile{host::TypedAction::Delete,"old-result",typed_fixture_digest("ordinary existing bytes"),{}}};refused([&]{static_cast<void>(bridge.prepare(duplicate,guard));});
        auto wrong_scope=current;wrong_scope.subject_id=typed_fixture_id('f');refused([&]{static_cast<void>(bridge.inspect(wrong_scope,deleted.request_id,guard));});
        auto versions=engine.version_count();host::Request undo{current,typed_fixture_id('1'),engine.generation(),host::Reverse{host::ReverseDirection::Undo,deleted.request_id,*deleted.journal_operation}};
        auto undo_preview=bridge.prepare(undo,guard);require(!undo_preview.preview().changes.front().before&&undo_preview.preview().changes.front().after==deleted.changes.front().before,"actual reverse preview did not use saved exact before");
        auto undo_approved=typed_fixture_approve(undo_preview.preview());reverted=bridge.apply(std::move(undo_preview),undo_approved,guard,now);
        require(reverted.outcome==host::Outcome::Committed&&reverted.reverses==deleted.journal_operation&&reverted.binding==current&&engine.generation()==3&&read_text(live,"old-result")=="ordinary existing bytes"&&engine.version_count()==versions,"actual typed driver Undo failed");
        host::Request redo{current,typed_fixture_id('2'),engine.generation(),host::Reverse{host::ReverseDirection::Redo,deleted.request_id,*deleted.journal_operation}};
        auto redo_preview=bridge.prepare(redo,guard);auto redo_approved=typed_fixture_approve(redo_preview.preview());forward=bridge.apply(std::move(redo_preview),redo_approved,guard,now);
        require(forward.outcome==host::Outcome::Committed&&forward.reverses==deleted.journal_operation&&engine.generation()==4&&!live.open("old-result")&&engine.version_count()==versions&&read_text(live,"keep-output")=="ordinary keep","actual typed driver Redo changed ordinary output/version content");
        Db check(root.reopen_child("journal-storage"),true);require(check.scalar("SELECT count(*) FROM host_requests")==5&&check.scalar("SELECT count(*) FROM frames")==10&&read_sql_state(check).generation==4,"adapter second or duplicate durable operation");
        std::cout<<"PASS reopen scoped exact origin/delta history + actual host Undo/Redo via same Bridge/journal; ordinary output untouched\n";
    }
    {
        Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto current=binding;++current.writer_epoch;current.lease=typed_fixture_id('8');FixtureEngineOperationPort port(engine,current);host::Bridge bridge(port);
        auto old=bridge.inspect(current,reverted.request_id,guard),next=bridge.inspect(current,forward.request_id,guard);
        require(old&&next&&old->binding==reverted.binding&&old->reverses==reverted.reverses&&old->changes==reverted.changes&&next->changes==forward.changes&&next->reverses==forward.reverses,"actual reversal history projection changed after reopen");
        auto blob=port.fixture_stage(typed_fixture_id('7'),"new authored file");host::Request create{current,typed_fixture_id('a'),engine.generation(),host::TypedFile{host::TypedAction::Create,"new-authored",{},blob}};
        auto preview=bridge.prepare(create,guard);auto approve=typed_fixture_approve(preview.preview());auto receipt=bridge.apply(std::move(preview),approve,guard,now);
        require(receipt.outcome==host::Outcome::Committed&&!receipt.changes.front().before&&read_text(live,"new-authored")=="new authored file"&&read_text(live,"keep-output")=="ordinary keep","explicit typed create failed or output changed");
        std::cout<<"PASS reversal origin and immutable refs survive restart; explicit typed create separate from ordinary results\n";
    }
}
HostRequest fixture_host_request(char key,U64 base){
    HostRequest h;h.request_id=std::string(32,key);h.request_digest=sha256_bytes(std::string("exact host input ")+key);h.review_id=std::string(32,'e');
    h.workspace=std::string(32,'1');h.subject_kind="study";h.subject=std::string(32,'2');h.actor=std::string(32,'3');h.task=std::string(32,'4');
    h.session=std::string(32,'5');h.lease=std::string(32,'6');h.project_revision=7;h.policy_revision=8;h.writer_epoch=9;h.base=base;return h;
}
void sqlite_host_no_effect_witness_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    for(const auto* name:{"tracked","ordinary","changed","replaced","removed","metadata","late"})write_new(live,name,"same");
    write_new(live,"untouched","ordinary keep");Copier copy(true);auto binding=typed_fixture_binding();auto guard=[](){return true;};auto now=[](){return U64{10};};
    std::map<char,HostIndexEntry> observed;
    auto inspect=[&](Engine& e,char id){return e.fixture_inspect_host(host_hex(binding.workspace),"study",host_hex(binding.subject_id),host_hex(typed_fixture_id(id)),guard);};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"tracked"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        // A schema1 conversation-only event has no direct-file witness, and
        // remains readable as such when mixed with schema4 observations.
        auto v=e.begin(Intent::Typed);auto p=e.seal(v);auto old=e.fixture_review_host_request(fixture_host_request('a',e.generation()),p);
        observed.emplace('a',e.fixture_submit_host(old,[&]{return std::move(p);},guard));
        FixtureEngineOperationPort port(e,binding);host::Bridge bridge(port);auto blob=port.fixture_stage(typed_fixture_id('1'),"same");
        auto run=[&](char key,Path path,bool tracked,const std::function<void()>& drift){
            auto stamp_before=stamp(*live.open(path));const auto versions=e.version_count();host::Request request{binding,typed_fixture_id(key),e.generation(),host::TypedFile{host::TypedAction::Replace,path,typed_fixture_digest("same"),blob}};
            auto p=bridge.prepare(request,guard);require(p.preview().verified_no_file_effect&&p.preview().changes.empty(),"exact typed no-effect preview unavailable");
            auto approval=typed_fixture_approve(p.preview());if(drift)drift();
            auto receipt=bridge.apply(std::move(p),approval,guard,now);require(receipt.outcome==(drift?host::Outcome::Conflict:host::Outcome::NoFileEffect)&&receipt.current_generation==0&&receipt.changes.empty(),"changed source incorrectly accepted as no-effect");
            auto row=inspect(e,key);require(row&&row->request.no_effect&&row->request.no_effect->path==path&&row->request.no_effect->before.live==stamp_before&&row->request.no_effect->sha256==sha256_bytes("same")&&
                row->request.no_effect->before.version.has_value()==tracked&&row->state==(drift?"conflict":"conversation_only")&&e.version_count()==versions&&e.generation()==0,"durable exact no-effect witness/state mismatch");
            // The same durable descriptor has the same review digest; duplicate
            // submission returns only that row, never re-evaluates a producer.
            require(parse_host_descriptor(host_descriptor(row->request))==row->request&&e.fixture_submit_host(row->request,[]()->Pending{throw std::runtime_error("no-effect duplicate producer called");},guard)==*row,"no-effect descriptor/replay differs");
            if(!drift)require(stamp(*live.open(path))==stamp_before,"intact no-effect changed original metadata or inode");
            observed.emplace(key,*row);
        };
        run('b',"tracked",true,{});run('c',"ordinary",false,{});
        std::cout<<"PASS tracked and previously ordinary exact no-effect: same inode/metadata, schema4 witness, no new generation/version; schema1 coexistence\n";
        run('d',"changed",false,[&]{overwrite(live,"changed","external edit");});
        run('e',"replaced",false,[&]{auto original=stamp(*live.open("replaced"));write_new(live,"competitor","same");live.rename_file("competitor","replaced");require(stamp(*live.open("replaced")).ino!=original.ino,"need different inode");});
        run('f',"removed",false,[&]{live.erase("removed");});
        run('7',"metadata",false,[&]{auto f=live.open("metadata",true);checked(::fchmod(f->get(),0400),"change ordinary metadata only");checked(::fsync(f->get()),"sync metadata drift");});
        run('8',"tracked",true,[&]{overwrite(live,"tracked","external touched protected data");});
        require(read_text(live,"changed")=="external edit"&&read_text(live,"replaced")=="same"&&!live.open("removed")&&metadata(*live.open("metadata")).mode==0400&&
            read_text(live,"tracked")=="external touched protected data"&&read_text(live,"untouched")=="ordinary keep","no-effect conflict mutated external or unrelated file");
        std::cout<<"PASS changed bytes, equal-byte replacement inode, missing input, mode-only drift, tracked before drift: durable conflict, not conversation_only\n";
        // Direct Engine admission guard can report further external change on
        // its final guard invocation; terminal observation must still refuse.
        host::TypedFile late{host::TypedAction::Replace,"late",typed_fixture_digest("same"),blob};auto pending=e.fixture_prepare_typed_driver(late,"same");
        auto reviewed=e.fixture_review_host_request(fixture_host_request('9',e.generation()),pending);unsigned calls=0;
        auto late_guard=[&]{if(++calls==4)overwrite(live,"late","arrival during final admission");return true;};
        auto result=e.fixture_submit_host(reviewed,[&]{return std::move(pending);},late_guard);
        require(calls>=4&&result.state=="conflict"&&read_text(live,"late")=="arrival during final admission"&&e.generation()==0,"late before drift not fenced");observed.emplace('9',result);
        std::cout<<"PASS before drift at final host guard does not become a no-effect terminal\n";
    }
    // A later physical edit is not grounds for rewriting a genuine earlier
    // historical observation; the old stamp/digest survives the same replay.
    overwrite(live,"ordinary","later edit after valid checkpoint");
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        for(const auto& [id,old]:observed){auto row=inspect(e,id);require(row&&*row==old,"historical no-effect/conflict witness changed on reopen");}
        auto old=inspect(e,'a');require(old&&!old->request.no_effect&&old->state=="conversation_only","legacy observation upgraded or lost");
        Db db(root.reopen_child("journal-storage"),true);require(db.scalar("SELECT count(*) FROM host_requests")==observed.size()&&db.scalar("SELECT count(*) FROM frames")==observed.size()+1&&
            db.scalar("SELECT count(*) FROM versions")==1&&read_sql_state(db).generation==0&&read_sql_state(db).pending==0&&e.version_count()==1,"no-effect added separate journal/version or unpublished state");
        std::cout<<"PASS reopen exact historical schema1/4 observations and conflicts after physical drift; original single frame/index and baseline version only\n";
    }
}
void sqlite_host_no_effect_precommit_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"tracked","baseline");write_new(live,"ordinary","same");Copier copy(true);auto original=stamp(*live.open("ordinary"));auto binding=typed_fixture_binding();auto guard=[](){return true;};auto now=[](){return U64{10};};
    {Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"tracked"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);}
    pid_t child=::fork();checked(child,"fork no-effect receipt fault");
    if(child==0){
        try{Copier local(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),local,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
            FixtureEngineOperationPort port(e,binding);host::Bridge bridge(port);auto blob=port.fixture_stage(typed_fixture_id('1'),"same");
            host::Request req{binding,typed_fixture_id('a'),0,host::TypedFile{host::TypedAction::Replace,"ordinary",typed_fixture_digest("same"),blob}};auto p=bridge.prepare(req,guard);auto approval=typed_fixture_approve(p.preview());
            e.fixture_fault(Fault::BeforeSqliteCommit);static_cast<void>(bridge.apply(std::move(p),approval,guard,now));::_exit(78);
        }catch(...){::_exit(79);}
    }
    int status{};while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait no-effect precommit child");}
    require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"no-effect fault missed SQLite COMMIT boundary");
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
    FixtureEngineOperationPort port(e,binding);host::Bridge bridge(port);require(!bridge.inspect(binding,typed_fixture_id('a'),guard)&&e.generation()==0&&!e.needs_recovery()&&e.events().empty()&&e.version_count()==1&&stamp(*live.open("ordinary"))==original,"uncommitted no-effect witness appeared durable or mutated ordinary original");
    Db db(root.reopen_child("journal-storage"),true);require(db.scalar("SELECT count(*) FROM frames")==1&&db.scalar("SELECT count(*) FROM sqlite_master WHERE name='host_requests'")==0,"uncommitted observation frame/index not atomically rolled back");
    std::cout<<"PASS fault before SQLite COMMIT rolls back no-effect event/index together; no file mutation/version or replay\n";
}
// Exact owner review tests: two real path changes, controlled process exit,
// no automatic resume, no external/native workload. Only fresh fixtures.
void sqlite_host_owner_recovery_case(bool interrupted){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"a","before-a");write_new(live,"b","before-b");write_new(live,"ordinary","keep");Copier copy(true);auto guard=[](){return true;};auto now=[](){return U64{10};};const auto request=fixture_host_request('a',0);const auto request_id=host_unhex<16>(request.request_id);
    {Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"a","b"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);}
    auto run_child=[&](const std::function<void(Engine&)>& fn){pid_t child=::fork();checked(child,"fork recovery fixture fault");
        if(child==0){try{Copier local(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),local,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);fn(e);::_exit(78);}catch(...){::_exit(79);}}
        int status{};while(::waitpid(child,&status,0)<0){if(errno!=EINTR)sysfail("wait recovery child");}require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"recovery fault did not reach actual boundary");};
    auto inspect=[&](Engine& e){return e.fixture_inspect_host(request.workspace,request.subject_kind,request.subject,request.request_id,guard).value();};
    run_child([&](Engine& e){auto v=e.begin(Intent::Typed);v.replace("a","after-a");v.erase("b");auto p=e.seal(v);auto h=e.fixture_review_host_request(request,p);
        e.fixture_fault(interrupted?Fault::AfterPrepare:Fault::AfterFirstPublish);static_cast<void>(e.fixture_submit_host(h,[&]{return std::move(p);},guard));});
    HostIndexEntry original;U64 baseline_versions{};
    auto refuse=[&](auto&& call){bool denied=false;try{call();}catch(const std::exception&){denied=true;}require(denied,"unsafe owner recovery accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        original=inspect(e);baseline_versions=e.version_count();require(e.needs_recovery()&&original.state=="prepared"&&e.generation()==0&&e.fixture_recovery_admissions().empty(),"original pending recovery unexpectedly resumed");
        require(read_text(live,"a")== (interrupted?"before-a":"after-a")&&read_text(live,"b")=="before-b","pending first path position differs");
        refuse([&]{static_cast<void>(e.recover_pending());});auto old=host_origin_binding(original.request);FixtureEngineOperationPort lost(e,old);refuse([&]{static_cast<void>(lost.fixture_prepare_recovery(request_id,1,guard));});
        auto owner=fixture_fresh_recovery_owner(original.request,'b');FixtureEngineOperationPort port(e,owner);auto wrong=owner;wrong.subject_id=typed_fixture_id('9');FixtureEngineOperationPort other(e,wrong);
        refuse([&]{static_cast<void>(other.fixture_prepare_recovery(request_id,1,guard));});refuse([&]{static_cast<void>(port.fixture_prepare_recovery(request_id,2,guard));});refuse([&]{static_cast<void>(port.fixture_prepare_recovery(typed_fixture_id('f'),1,guard));});
        auto make=[&]{return port.fixture_prepare_recovery(request_id,1,guard);};auto token=make();const auto& preview=token.preview();require(preview.observations.size()==2&&preview.observations[0].applied==!interrupted&&!preview.observations[1].applied&&preview.owner.actor!=original.request.actor&&preview.prepared_digest.size()==64,"review lacks exact physical positions/current recovery actor");
        auto approval=fixture_approve_recovery(token,owner);approval.allowed=false;require(port.fixture_apply_recovery(std::move(token),approval,guard,now).outcome==host::Outcome::Denied,"owner cancellation approved recovery");
        refuse([&]{static_cast<void>(port.fixture_apply_recovery(std::move(token),approval,guard,now));});
        auto forged=make();approval=fixture_approve_recovery(forged,owner);approval.exact_review_digest=typed_fixture_digest("forged approval");require(port.fixture_apply_recovery(std::move(forged),approval,guard,now).outcome==host::Outcome::Denied,"forged approval resumed");
        auto expired=make();approval=fixture_approve_recovery(expired,owner);approval.deadline_tick=10;require(port.fixture_apply_recovery(std::move(expired),approval,guard,now).outcome==host::Outcome::Denied,"expired approval resumed");
        auto revoked=make();approval=fixture_approve_recovery(revoked,owner);require(port.fixture_apply_recovery(std::move(revoked),approval,[]{return false;},now).outcome==host::Outcome::Denied,"revoked owner resumed");
        require(e.fixture_recovery_admissions().empty()&&inspect(e)==original&&e.generation()==0&&read_text(live,"b")=="before-b","denied recovery altered authority or live data");
        if(!interrupted){
            // Same published inode, bytes, mode and mtime: only ctime changes.
            // Position remains recognizable, but the approved fresh observation
            // no longer matches and MUST NOT move the second file.
            auto stale=make();approval=fixture_approve_recovery(stale,owner);auto prior=stamp(*live.open("a"));
            {auto f=live.open("a",true);checked(::fchmod(f->get(),0400),"alter applied metadata");checked(::fchmod(f->get(),prior.mode),"restore applied mode");checked(::fsync(f->get()),"sync applied metadata");}
            require(stamp(*live.open("a"))!=prior&&read_text(live,"a")=="after-a","stale observation setup");
            require(port.fixture_apply_recovery(std::move(stale),approval,guard,now).outcome==host::Outcome::Conflict&&e.fixture_recovery_admissions().empty()&&read_text(live,"b")=="before-b","stale applied path review caused partial publish");
            std::cout<<"PASS fresh exact owner review: old legacy/foreign scope/operation/nonce/expiry/revocation/cancel/replay denied; stale same-inode after observation refuses all remaining moves\n";
            auto retry=make();auto exact=retry.preview();approval=fixture_approve_recovery(retry,owner);auto done=port.fixture_apply_recovery(std::move(retry),approval,guard,now);
            require(done.outcome==host::Outcome::Committed&&done.authority&&done.authority->request==original.request&&e.generation()==1&&e.fixture_recovery_admissions()==std::vector<RecoveryAdmission>{exact}&&read_text(live,"a")=="after-a"&&!live.open("b"),"owner-reviewed partial recovery did not complete original receipt");
        }
    }
    if(interrupted){
        auto first=fixture_fresh_recovery_owner(original.request,'b');
        auto resume_child=[&](Fault fault,const host::Binding& owner){run_child([&](Engine& e){FixtureEngineOperationPort port(e,owner);auto token=port.fixture_prepare_recovery(request_id,1,guard);auto approval=fixture_approve_recovery(token,owner);e.fixture_fault(fault);static_cast<void>(port.fixture_apply_recovery(std::move(token),approval,guard,now));});};
        resume_child(Fault::BeforeSqliteCommit,first);
        {
            Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);Db db(root.reopen_child("journal-storage"),true);
            require(e.fixture_recovery_admissions().empty()&&inspect(e)==original&&db.scalar("SELECT count(*) FROM frames")==2&&read_text(live,"a")=="before-a"&&read_text(live,"b")=="before-b","precommit recovery approval escaped or moved a file");
            std::cout<<"PASS crash before recovery admission SQLite COMMIT rolls back review + frame, original PREPARED remains and no moves\n";
            FixtureEngineOperationPort port(e,first);auto token=port.fixture_prepare_recovery(request_id,1,guard);auto approval=fixture_approve_recovery(token,first);unsigned calls=0;
            // Two owner checks before durable admission; revoke upon the very
            // first post-admission publication guard. Persisted review is not
            // a standing authority, and no path can be moved on this attempt.
            auto revoking=[&]{return ++calls<=2;};auto stopped=port.fixture_apply_recovery(std::move(token),approval,revoking,now);
            require(stopped.outcome==host::Outcome::RecoveryRequired&&e.fixture_recovery_admissions().size()==1&&read_text(live,"a")=="before-a"&&read_text(live,"b")=="before-b","revocation after durable admission moved path");
        }
        auto second=fixture_fresh_recovery_owner(original.request,'c',2);resume_child(Fault::AfterFirstPublish,second);
        {
            Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
            require(e.needs_recovery()&&e.generation()==0&&e.fixture_recovery_admissions().size()==2&&read_text(live,"a")=="after-a"&&read_text(live,"b")=="before-b","second admission was treated as standing permission");
            FixtureEngineOperationPort stale(e,second);refuse([&]{static_cast<void>(stale.fixture_prepare_recovery(request_id,1,guard));});
            auto third=fixture_fresh_recovery_owner(original.request,'d',3);FixtureEngineOperationPort port(e,third);host::Bridge bridge(port);auto token=port.fixture_prepare_recovery(request_id,1,guard);require(token.preview().observations[0].applied&&!token.preview().observations[1].applied,"new review did not recapture partial publication");
            auto approval=fixture_approve_recovery(token,third);port.fixture_drop_next_reply();auto unknown=port.fixture_apply_recovery(std::move(token),approval,guard,now);require(unknown.outcome==host::Outcome::TransportUnknown&&!unknown.authority,"lost actual recovery commit fabricated receipt");
            auto actual=bridge.inspect(third,request_id,guard);require(actual&&actual->outcome==host::Outcome::Committed&&actual->binding==host_origin_binding(original.request)&&actual->journal_operation==1,"lost recovery reply lost or changed original origin");
            std::cout<<"PASS revoked durable admission + second recovery crash; stale owner refused, third fresh review recaptures positions, lost commit reply queries exact original receipt\n";
        }
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);auto terminal=inspect(e);Db db(root.reopen_child("journal-storage"),true);
        require(terminal.request==original.request&&terminal.operation==1&&terminal.generation==1&&terminal.state=="committed"&&e.generation()==1&&!e.needs_recovery()&&e.version_count()==baseline_versions&&
            read_text(live,"a")=="after-a"&&!live.open("b")&&read_text(live,"ordinary")=="keep"&&e.fixture_recovery_admissions().size()==(interrupted?3U:1U)&&db.scalar("SELECT count(*) FROM host_requests")==1&&db.scalar("SELECT count(*) FROM frames")== (interrupted?7U:4U),"reopened recovery history split operation, wrong original scope/paths or extra versions");
        for(const auto& a:e.fixture_recovery_admissions())require(a.request_id==request.request_id&&a.operation==1&&a.owner.actor!=original.request.actor&&a.review_digest==recovery_review_digest(a),"recovery actor or exact evidence lost");
        std::cout<<"PASS reopened original one operation/receipt and separate owner-admission evidence in same journal; no producer rerun, no unrelated output changes\n";
    }
}
#include "wte_host_timeline_test.inc"
HostRequest fixture_host_reverse_request(char key,U64 base,const HostIndexEntry& original,std::string direction){
    auto h=fixture_host_request(key,base);h.actor=std::string(32,'7');h.task=std::string(32,'8');h.session=std::string(32,'9');
    h.reversal=HostReversal{original.request.request_id,std::move(direction),original.operation};return h;
}
void sqlite_host_reversal_joint_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    for(const auto& p:{"source",".venv/dep",".venv/fixed","lock.yml","other"})write_new(live,p,"before");
    write_new(live,"ordinary","output");
    Copier copy(true);auto guard=[](){return true;};HostIndexEntry original,undo,redo;U64 versions=0;
    auto reject=[&](auto&& fn){bool failed=false;try{fn();}catch(const std::exception&){failed=true;}require(failed,"unverified host reversal accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source",".venv/dep",".venv/fixed","lock.yml","other"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("source","after source");v.replace(".venv/dep","after dep");v.replace("lock.yml","after lock");auto p=e.seal(v);
        auto host=fixture_host_request('a',0);host.dependency=HostDependency{{".venv/dep",".venv/fixed","lock.yml"},sha256_bytes("before compatibility"),sha256_bytes("after compatibility"),{}, {}};
        auto prepared=e.fixture_review_host_request(host,p);original=e.fixture_submit_host(prepared,[&]{return std::move(p);},guard);
        auto unrelated=e.begin(Intent::Typed);unrelated.replace("other","later unrelated actor");require(e.commit(e.seal(unrelated),"other actor")==2,"unrelated operation failed");versions=e.version_count();
        reject([&]{static_cast<void>(e.undo(original.operation,"legacy"));});
        auto h=fixture_host_reverse_request('b',e.generation(),original,"undo");h.reversal->original_request=std::string(32,'f');reject([&]{static_cast<void>(e.fixture_review_host_reversal(h));});
        h=fixture_host_reverse_request('b',e.generation(),original,"undo");auto reviewed=e.fixture_review_host_reversal(h);
        require(reviewed.dependency->root_before==original.request.dependency->root_after&&reviewed.dependency->root_after==original.request.dependency->root_before,"undo selected dependency roots not reversed");
        undo=e.fixture_submit_host_reversal(reviewed,guard);require(undo.state=="committed"&&undo.operation==3&&undo.generation==3&&e.fixture_host_committed_changes(undo,guard).size()==3&&e.version_count()==versions,"host undo joint commit failed");
        require(read_text(live,"source")=="before"&&read_text(live,".venv/dep")=="before"&&read_text(live,"lock.yml")=="before"&&read_text(live,"other")=="later unrelated actor"&&read_text(live,"ordinary")=="output","undo clobbered or mixed dependencies");
        require(e.fixture_submit_host_reversal(reviewed,guard)==undo&&e.generation()==3,"host reversal repeated");
        auto changed=reviewed;changed.reversal->direction="redo";reject([&]{static_cast<void>(e.fixture_submit_host_reversal(changed,guard));});
        changed=reviewed;changed.actor=std::string(32,'1');reject([&]{static_cast<void>(e.fixture_submit_host_reversal(changed,guard));});
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto current=e.fixture_inspect_host(undo.request.workspace,undo.request.subject_kind,undo.request.subject,undo.request.request_id,guard);
        require(current&&*current==undo&&current->request.actor!=original.request.actor&&current->request.reversal->original_operation==original.operation,"undo origin lost on replay");
        auto h=fixture_host_reverse_request('c',e.generation(),original,"redo");auto reviewed=e.fixture_review_host_reversal(h);require(reviewed.dependency==original.request.dependency,"redo did not bind original dependency transition");
        redo=e.fixture_submit_host_reversal(reviewed,guard);require(redo.state=="committed"&&redo.operation==4&&redo.generation==4&&e.version_count()==versions&&
            read_text(live,"source")=="after source"&&read_text(live,".venv/dep")=="after dep"&&read_text(live,"lock.yml")=="after lock"&&read_text(live,"other")=="later unrelated actor"&&read_text(live,"ordinary")=="output","host redo joint restore failed");
        require(e.fixture_submit_host_reversal(reviewed,guard)==redo&&e.generation()==4,"host redo repeated");
        Db check(root.reopen_child("journal-storage"),true);require(check.scalar("SELECT count(*) FROM host_requests")==3&&check.scalar("SELECT count(*) FROM frames")==9,"host reversal separate/duplicate event");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        require(e.fixture_inspect_host(original.request.workspace,original.request.subject_kind,original.request.subject,original.request.request_id,guard)==original&&
            e.fixture_submit_host_reversal(redo.request,guard)==redo&&e.fixture_host_committed_changes(redo,guard).size()==3,"mixed schema original/reversal exact history mismatch");
    }
    std::cout<<"PASS host Undo/Redo new identities, same selected dependency roots reversed/forward, disjoint later actor + ordinary output preserved across reopen\n";
}
void sqlite_host_reversal_conflict_case(bool dependency_aba,bool redo_stale){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    for(const auto& p:{"source",".venv/dep",".venv/fixed","other"})write_new(live,p,"before");
    write_new(live,"ordinary","keep");
    Copier copy(true);auto guard=[](){return true;};HostIndexEntry original;const auto changed_path=dependency_aba?".venv/fixed":redo_stale?"other":"source";
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source",".venv/dep",".venv/fixed","other"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("source","after source");v.replace(".venv/dep","after dep");auto p=e.seal(v);auto h=fixture_host_request('a',0);
        h.dependency=HostDependency{{".venv/dep",".venv/fixed"},sha256_bytes("old compatibility"),sha256_bytes("new compatibility"),{}, {}};
        auto reviewed=e.fixture_review_host_request(h,p);original=e.fixture_submit_host(reviewed,[&]{return std::move(p);},guard);
        if(redo_stale){auto undo=e.fixture_review_host_reversal(fixture_host_reverse_request('b',e.generation(),original,"undo"));require(e.fixture_submit_host_reversal(undo,guard).state=="committed","host undo setup");}
        // Later actor changes a path, then (except redo-stale) reverses to
        // identical bytes/version. Selected dependency root may be equal;
        // path revision must still fence original old host undo.
        auto other=e.begin(Intent::Typed);other.replace(changed_path,"later actor");auto id=e.commit(e.seal(other),"other actor").value();
        if(!redo_stale)require(e.undo(id,"other actor")&&read_text(live,changed_path)==(dependency_aba?"before":"after source"),"ABA setup failed");
    }
    // Reopened Engine must reconstruct dependency revision witness from the
    // same terminal history, not rely on prior process memory.
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
    auto generation=e.generation();bool denied=false;try{static_cast<void>(e.fixture_review_host_reversal(fixture_host_reverse_request('d',generation,original,redo_stale?"redo":"undo")));}catch(const std::exception&){denied=true;}
    require(denied&&e.generation()==generation&&read_text(live,"ordinary")=="keep","stale host reversal accepted");
    if(!redo_stale)require(read_text(live,"source")=="after source"&&read_text(live,".venv/dep")=="after dep","rejected undo changed content");
    else require(read_text(live,"source")=="before"&&read_text(live,".venv/dep")=="before"&&read_text(live,"other")=="later actor","stale redo overwrote later state");
    std::cout<<"PASS reopened host reversal rejected "<<(dependency_aba?"unchanged selected dependency ABA":redo_stale?"redo after later unrelated generation":"affected path ABA")<<"\n";
}
void sqlite_host_reversal_existing_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"tracked","baseline");write_new(live,"result","ordinary existing bytes");write_new(live,"other-result","unrelated generated");Copier copy(true);auto guard=[](){return true;};
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"tracked"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
    auto p=e.prepare_existing(e.review_existing("result"),ExistingAction::Delete);auto h=e.fixture_review_host_request(fixture_host_request('a',0),p);auto original=e.fixture_submit_host(h,[&]{return std::move(p);},guard);
    auto versions=e.version_count();require(!live.open("result")&&versions==2,"host existing delete baseline");
    auto undo=e.fixture_review_host_reversal(fixture_host_reverse_request('b',e.generation(),original,"undo"));auto actual=e.fixture_submit_host_reversal(undo,guard);
    require(actual.state=="committed"&&read_text(live,"result")=="ordinary existing bytes"&&read_text(live,"other-result")=="unrelated generated"&&e.version_count()==versions,"explicit later-existing undo differs");
    auto redo=e.fixture_review_host_reversal(fixture_host_reverse_request('c',e.generation(),original,"redo"));actual=e.fixture_submit_host_reversal(redo,guard);
    require(actual.state=="committed"&&!live.open("result")&&read_text(live,"other-result")=="unrelated generated"&&e.version_count()==versions,"explicit later-existing redo affected ordinary output");
    std::cout<<"PASS host reversal only restores/deletes actual explicitly reviewed existing output, no unrelated generated output/history\n";
}
void sqlite_host_reversal_fault_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"data","before");write_new(live,".venv/dep","before dep");write_new(live,"ordinary","untouched");Copier copy(true);auto guard=[](){return true;};HostIndexEntry original,undo,redo;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"data",".venv/dep"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("data","after");v.replace(".venv/dep","after dep");auto p=e.seal(v);auto h=fixture_host_request('a',0);
        h.dependency=HostDependency{{".venv/dep"},sha256_bytes("old compat"),sha256_bytes("new compat"),{}, {}};auto review=e.fixture_review_host_request(h,p);original=e.fixture_submit_host(review,[&]{return std::move(p);},guard);
    }
    auto fault=[&](Fault point,char id,std::string direction){
        pid_t pid=::fork();require(pid>=0,"host reversal fault fork");if(pid==0){try{
            Copier c(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),c,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
            auto request=e.fixture_review_host_reversal(fixture_host_reverse_request(id,e.generation(),original,direction));e.fixture_fault(point);static_cast<void>(e.fixture_submit_host_reversal(request,guard));::_exit(78);
        }catch(...){::_exit(79);}}
        int status=0;require(::waitpid(pid,&status,0)==pid&&WIFEXITED(status)&&WEXITSTATUS(status)==77,"host reversal fault not reached");
    };
    fault(Fault::BeforeSqliteCommit,'d',"undo");
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto q=fixture_host_request('d',1);require(!e.fixture_inspect_host(q.workspace,q.subject_kind,q.subject,q.request_id,guard)&&!e.needs_recovery()&&e.generation()==1&&read_text(live,"data")=="after","aborted host reversal escaped SQL transaction");
    }
    fault(Fault::AfterPrepare,'b',"undo");
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto q=fixture_host_request('b',1);auto pending=e.fixture_inspect_host(q.workspace,q.subject_kind,q.subject,q.request_id,guard);
        require(pending&&pending->state=="prepared"&&pending->request.reversal&&pending->request.reversal->original_operation==original.operation&&e.needs_recovery()&&e.fixture_submit_host_reversal(pending->request,guard)==*pending,"host undo pending identity lost");
        require(fixture_owner_resume(e,*pending,guard).outcome==host::Outcome::Committed&&read_text(live,"data")=="before"&&read_text(live,".venv/dep")=="before dep","host undo recovery failed");
        undo=e.fixture_inspect_host(q.workspace,q.subject_kind,q.subject,q.request_id,guard).value();require(undo.state=="committed"&&undo.operation==2&&undo.generation==2,"host recovery lost undo identity");
    }
    fault(Fault::AfterCommit,'c',"redo");
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto q=fixture_host_request('c',2);redo=e.fixture_inspect_host(q.workspace,q.subject_kind,q.subject,q.request_id,guard).value();Db check(root.reopen_child("journal-storage"),true);
        require(redo.state=="committed"&&redo.operation==3&&redo.generation==3&&e.fixture_submit_host_reversal(redo.request,guard)==redo&&!e.needs_recovery()&&e.generation()==3&&
            check.scalar("SELECT count(*) FROM frames")==8&&check.scalar("SELECT count(*) FROM host_requests")==3&&read_text(live,"data")=="after"&&read_text(live,".venv/dep")=="after dep"&&read_text(live,"ordinary")=="untouched","lost reversal reply duplicated or mixed state");
    }
    std::cout<<"PASS preCOMMIT host reversal rollback, durable undo-PREPARED recovery and redo-terminal lost reply; same request/roots/history, no re-execution\n";
}
void sqlite_host_mixed_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source.txt","before source");write_new(live,".venv/dep","before dep");write_new(live,".venv/unused","untouched lower");write_new(live,"lock.yml","before lock");write_new(live,"result.txt","old ordinary");write_new(live,"ordinary-keep","keep ordinary");
    Copier copy(true);auto guard=[](){return true;};HostRequest reviewed,deleted,checkpoint;HostIndexEntry first,dropped,noop;U64 producer_calls=0;
    auto reject=[&](auto&& fn){bool failed=false;try{fn();}catch(const std::exception&){failed=true;}require(failed,"unverified host request accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source.txt",".venv/dep",".venv/unused","lock.yml"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto legacy=e.begin(Intent::Typed);legacy.replace("source.txt","legacy source");require(e.commit(e.seal(legacy),"legacy")==1,"legacy setup");
    }
    // Old-format database lacking host_requests table, with only old frames.
    {Db db(root.reopen_child("journal-storage"),true);require(db.scalar("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='host_requests'")==0,"legacy unused host table created");}
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("source.txt","host source");v.replace(".venv/dep","host dep");v.replace("lock.yml","host lock");auto p=e.seal(v);
        auto h=fixture_host_request('a',e.generation());h.dependency=HostDependency{{".venv/dep",".venv/unused","lock.yml"},sha256_bytes("old compatibility"),sha256_bytes("new compatibility"),{}, {}};
        reviewed=e.fixture_review_host_request(h,p);require(reviewed.dependency->root_before!=reviewed.dependency->root_after,"actual dependency roots not separated");
        // Wrong sealed payload cannot use the reviewed authorization, even
        // with the same exact correlation ID and current generation.
        auto bad_view=e.begin(Intent::Typed);bad_view.replace("source.txt","not reviewed");auto bad=e.seal(bad_view);
        reject([&]{static_cast<void>(e.fixture_submit_host(reviewed,[&]{return std::move(bad);},guard));});
        first=e.fixture_submit_host(reviewed,[&]{++producer_calls;return std::move(p);},guard);
        require(first.state=="committed"&&first.operation==2&&first.generation==2&&producer_calls==1&&e.fixture_host_committed_changes(first,guard).size()==3,"actual host typed commit failed");
        auto replayed=e.fixture_submit_host(reviewed,[&]()->Pending{++producer_calls;throw std::runtime_error("must not run");},guard);require(replayed==first&&producer_calls==1,"duplicate host request produced operation");
        auto changed=reviewed;changed.request_digest=sha256_bytes("changed request");reject([&]{static_cast<void>(e.fixture_submit_host(changed,[&]()->Pending{++producer_calls;throw std::runtime_error("must not run");},guard));});
        changed=reviewed;changed.workspace=std::string(32,'9');reject([&]{static_cast<void>(e.fixture_submit_host(changed,[&]()->Pending{++producer_calls;throw std::runtime_error("must not run");},guard));});
        reject([&]{static_cast<void>(e.fixture_inspect_host(std::string(32,'9'),reviewed.subject_kind,reviewed.subject,reviewed.request_id,guard));});
        reject([&]{static_cast<void>(e.undo(first.operation,"legacy reversal"));});
        Db check(root.reopen_child("journal-storage"),true);require(check.scalar("SELECT count(*) FROM frames")==5&&check.scalar("SELECT count(*) FROM host_requests")==1&&read_sql_state(check).generation==2,"host journal duplicate or split event");
        require(read_text(live,".venv/dep")=="host dep"&&read_text(live,".venv/unused")=="untouched lower"&&read_text(live,"lock.yml")=="host lock"&&read_text(live,"ordinary-keep")=="keep ordinary","joint dependency/source effects differ");
        std::cout<<"PASS legacy no-host schema read, exact reviewed typed source+dependency+lock commit, same-ID payload/scope conflicts and single producer\n";
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto lookup=e.fixture_inspect_host(reviewed.workspace,reviewed.subject_kind,reviewed.subject,reviewed.request_id,guard);
        require(lookup&&*lookup==first&&e.fixture_host_committed_changes(*lookup,guard).size()==3&&lookup->request.dependency==reviewed.dependency,"host provenance/dependency lookup lost on restart");
        auto retry=e.fixture_submit_host(reviewed,[&]()->Pending{++producer_calls;throw std::runtime_error("must not run");},guard);require(retry==first&&producer_calls==1,"reopen duplicate reran producer");
        auto p=e.prepare_existing(e.review_existing("result.txt"),ExistingAction::Delete);deleted=e.fixture_review_host_request(fixture_host_request('b',e.generation()),p);
        dropped=e.fixture_submit_host(deleted,[&]{++producer_calls;return std::move(p);},guard);require(dropped.state=="committed"&&dropped.operation==3&&!live.open("result.txt")&&read_text(live,"ordinary-keep")=="keep ordinary","host later existing delete failed");
        auto v=e.begin(Intent::Typed);auto q=e.seal(v);checkpoint=e.fixture_review_host_request(fixture_host_request('c',e.generation()),q);
        const auto versions=e.version_count();noop=e.fixture_submit_host(checkpoint,[&]{++producer_calls;return std::move(q);},guard);
        require(noop.state=="conversation_only"&&noop.generation==3&&e.generation()==3&&e.version_count()==versions,"host no effect made file generation/version");
        std::cout<<"PASS restart exact old request receipt and actual PreparedExisting delete; ordinary output retained; no-effect checkpoint does not add version/generation\n";
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto later=e.fixture_inspect_host(deleted.workspace,deleted.subject_kind,deleted.subject,deleted.request_id,guard);auto none=e.fixture_inspect_host(checkpoint.workspace,checkpoint.subject_kind,checkpoint.subject,checkpoint.request_id,guard);
        require(later&&*later==dropped&&none&&*none==noop&&e.fixture_host_committed_changes(*later,guard).size()==1&&!e.fixture_host_committed_changes(*later,guard).front().after,"reopened host delete/checkpoint index wrong");
        reject([&]{static_cast<void>(e.fixture_host_committed_changes(*none,guard));});require(producer_calls==3,"producer count after restarts");
    }
    // Derived unique mapping is checked against the original wire frames,
    // never trusted simply because sqlite row exists.
    {Db db(root.reopen_child("journal-storage"));db.exec("UPDATE host_requests SET state='prepared' WHERE operation=2");}
    reject([&]{Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);});
    std::cout<<"PASS corrupted host SQLite lookup index rejected by authoritative frame replay\n";
}
void sqlite_host_dependency_drift_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,".venv/dep","before");write_new(live,".venv/fixed","unchanged");write_new(live,"source","before source");Copier copy(true);auto guard=[](){return true;};
    HostIndexEntry result;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{".venv/dep",".venv/fixed","source"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto view=e.begin(Intent::Typed);view.replace(".venv/dep","after");view.replace("source","after source");auto p=e.seal(view);
        auto host=fixture_host_request('f',0);host.dependency=HostDependency{{".venv/dep",".venv/fixed"},sha256_bytes("base"),sha256_bytes("next"),{}, {}};
        auto review=e.fixture_review_host_request(host,p);overwrite(live,".venv/fixed","external competitor");
        result=e.fixture_submit_host(review,[&]{return std::move(p);},guard);
        require(result.state=="conflict"&&e.generation()==0&&read_text(live,"source")=="before source"&&read_text(live,".venv/dep")=="before"&&read_text(live,".venv/fixed")=="external competitor","selected lower drift not fenced");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto lookup=e.fixture_inspect_host(result.request.workspace,result.request.subject_kind,result.request.subject,result.request.request_id,guard);
        require(lookup&&*lookup==result&&!e.needs_recovery()&&e.generation()==0,"host conflict receipt not durable");
        require(e.fixture_submit_host(result.request,[]()->Pending{throw std::runtime_error("must not rerun conflict");},guard)==result,"host conflict retried producer");
    }
    std::cout<<"PASS unmodified selected dependency changed externally after review; whole host operation conflicted durably without file publish\n";
}
void sqlite_host_fault_case(Fault fault){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"data","before");write_new(live,"ordinary","untouched");Copier copy(true);auto guard=[](){return true;};
    {Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"data"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);}
    const auto pid=::fork();require(pid>=0,"host fault fork");if(pid==0){try{
        Copier c(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),c,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("data","after");auto p=e.seal(v);auto h=e.fixture_review_host_request(fixture_host_request('d',0),p);
        e.fixture_fault(fault);static_cast<void>(e.fixture_submit_host(h,[&]{return std::move(p);},guard));::_exit(78);
    }catch(...){::_exit(79);}}
    int status=0;require(::waitpid(pid,&status,0)==pid&&WIFEXITED(status)&&WEXITSTATUS(status)==77,"host fault injection not reached");
    Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
    auto query=fixture_host_request('d',0);auto found=e.fixture_inspect_host(query.workspace,query.subject_kind,query.subject,query.request_id,guard);
    Db check(root.reopen_child("journal-storage"),true);
    if(fault==Fault::BeforeSqliteCommit){
        require(!found&&!e.needs_recovery()&&e.generation()==0&&check.scalar("SELECT count(*) FROM frames")==1&&check.scalar("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='host_requests'")==0&&read_text(live,"data")=="before","uncommitted host index/frame survived");
        std::cout<<"PASS interrupted same SQLite PREPARED txn discarded both host row and frame; no filesystem publish\n";return;
    }
    require(found&&found->operation==1&&found->request.request_id==query.request_id,"host lost response lookup missing");
    auto never=[]()->Pending{throw std::runtime_error("must not rerun original producer");};
    require(e.fixture_submit_host(found->request,never,guard)==*found,"duplicate past fault lost idempotency");
    if(fault==Fault::AfterPrepare){
        require(found->state=="prepared"&&e.needs_recovery()&&read_text(live,"data")=="before","pending host state fabricated");
        require(fixture_owner_resume(e,*found,guard).outcome==host::Outcome::Committed,"host recovery failed");auto done=e.fixture_inspect_host(query.workspace,query.subject_kind,query.subject,query.request_id,guard);
        require(done&&done->state=="committed"&&done->request==found->request&&e.fixture_submit_host(done->request,never,guard)==*done,"recovery lost host identity");
    }else require(found->state=="committed"&&!e.needs_recovery(),"terminal lost reply not committed");
    require(e.generation()==1&&check.scalar("SELECT count(*) FROM frames")== (fault==Fault::AfterPrepare?4:3)&&check.scalar("SELECT count(*) FROM host_requests")==1&&read_text(live,"data")=="after"&&read_text(live,"ordinary")=="untouched","host recovery duplicated publication or ordinary output changed");
    std::cout<<"PASS lost host reply at "<<(fault==Fault::AfterPrepare?"durable PREPARED + explicit recovery":"durable terminal")<<"; exact request returned, producer not repeated\n";
}
void sqlite_index_pin_gc_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    std::vector<Path> paths;for(unsigned i=100;i<115;++i){auto p="item-"+std::to_string(i);write_new(live,p,"before");paths.push_back(p);}write_new(live,"ordinary","kept");
    Copier copy(true);std::vector<DerivedRootWitness> roots;DerivedPinInventory inventory{0,{},true};DerivedPin process{},reader{},draft{},history{};SqlState current;
    auto add=[&](Engine& e,DerivedPin& pin,DerivedPinKind kind,std::string id){
        pin={std::move(id),kind,roots.back().state.seq,roots.back().pages.root};e.fixture_pin_index_root(roots.back().state,inventory,pin);
        ++inventory.epoch;inventory.pins.push_back(pin);std::sort(inventory.pins.begin(),inventory.pins.end(),[](const auto& a,const auto& b){return a.id<b.id;});
    };
    auto release=[&](Engine& e,const DerivedPin& pin,bool reviewed){e.fixture_release_index_pin(current,inventory,pin,reviewed);++inventory.epoch;
        inventory.pins.erase(std::remove(inventory.pins.begin(),inventory.pins.end(),pin),inventory.pins.end());};
    auto denied=[&](auto&& call){bool rejected=false;try{call();}catch(const std::exception&){rejected=true;}require(rejected,"unsafe derived GC/pin accepted");};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,paths,root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        e.fixture_publish_index_pages(e.fixture_index_head());roots.push_back(e.fixture_index_root_witness());add(e,history,DerivedPinKind::History,"history-pin");add(e,process,DerivedPinKind::Process,"controlled-process");
        auto a=e.begin(Intent::Typed);a.replace(paths.back(),"after-A");require(e.commit(e.seal(a),"A")==1,"first terminal");
        e.fixture_publish_index_pages(e.fixture_index_head());roots.push_back(e.fixture_index_root_witness());add(e,reader,DerivedPinKind::Reader,"reader-pin");add(e,draft,DerivedPinKind::Draft,"saved-draft");
        auto b=e.begin(Intent::Typed);b.replace(paths.front(),"after-B");require(e.commit(e.seal(b),"B")==2,"second terminal");
        current=e.fixture_index_head();e.fixture_publish_index_pages(current);roots.push_back(e.fixture_index_root_witness());
        auto gc=[&](const DerivedPinInventory& pins,const std::vector<DerivedRootWitness>& witnesses,U64 retired){return e.fixture_collect_index_pages(current,pins,witnesses,{retired});};
        denied([&]{static_cast<void>(gc(inventory,roots,roots[0].state.seq));});denied([&]{static_cast<void>(gc(inventory,roots,roots[1].state.seq));});
        auto stale=inventory;--stale.epoch;denied([&]{static_cast<void>(gc(stale,roots,roots[1].state.seq));});
        auto incomplete=inventory;incomplete.complete=false;denied([&]{static_cast<void>(gc(incomplete,roots,roots[1].state.seq));});
        incomplete=inventory;incomplete.pins.pop_back();denied([&]{static_cast<void>(gc(incomplete,roots,roots[1].state.seq));});
        auto missing=roots;missing.pop_back();denied([&]{static_cast<void>(gc(inventory,missing,roots[1].state.seq));});
        missing=roots;missing[0].pages.pages.erase(missing[0].pages.pages.begin());denied([&]{static_cast<void>(gc(inventory,missing,roots[1].state.seq));});
        denied([&]{static_cast<void>(e.fixture_collect_index_pages(roots[1].state,inventory,roots,{roots[0].state.seq}));});
        Db check(root.reopen_child("journal-storage"),true);require(read_derived_pins(check)==inventory.pins&&derived_pin_epoch(check)==inventory.epoch&&read_sql_state(check)==current,"denial changed pin/journal");
        std::cout<<"PASS durable history/process/reader/draft pins; stale head/epoch or missing root/page/pin proof denied\n";
    }
    // Unknown orphan cache page has no trusted retired-root witness; never sweep.
    const auto orphan=sha256_bytes("unknown private page");{
        Db db(root.reopen_child("journal-storage"));Statement put(db.get(),"INSERT INTO derived_index_pages VALUES(?,?)");put.text(1,orphan);put.blob(2,"unknown private page");put.done();
    }
    // Host has exact child launch/wait receipt. No generic PID lookup or TTL
    // release. Process exit alone never mutates the durable pin row.
    pid_t child=::fork();require(child>=0,"controlled pin process fork");if(child==0)::_exit(77);
    int status=0;const bool reaped=::waitpid(child,&status,0)==child&&WIFEXITED(status)&&WEXITSTATUS(status)==77;require(reaped,"controlled process not reaped");
    U64 pages_before=0,versions_before=0,epoch_before=0;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        Db check(root.reopen_child("journal-storage"),true);require(read_derived_pins(check)==inventory.pins,"process crash auto-released pin");
        denied([&]{e.fixture_release_index_pin(current,inventory,process,false);});
        auto wrong=process;wrong.root_hash=sha256_bytes("incorrect root");denied([&]{e.fixture_release_index_pin(current,inventory,wrong,true);});
        auto old=inventory;release(e,process,reaped);denied([&]{e.fixture_release_index_pin(current,old,process,true);});
        // Reader transaction is explicitly ended by host before release.
        check.exec("BEGIN");require(check.scalar("SELECT count(*) FROM derived_index_roots")==3,"reader snapshot roots");
        denied([&]{static_cast<void>(e.fixture_collect_index_pages(current,inventory,roots,{roots[1].state.seq}));});
        check.exec("COMMIT");release(e,reader,true);
        denied([&]{static_cast<void>(e.fixture_collect_index_pages(current,inventory,roots,{roots[1].state.seq}));}); // draft still pinned
        release(e,draft,true);require(read_derived_pins(check)==std::vector<DerivedPin>{history}&&derived_pin_epoch(check)==inventory.epoch,"only history pin expected");
        pages_before=check.scalar("SELECT count(*) FROM derived_index_pages");versions_before=check.scalar("SELECT count(*) FROM versions");epoch_before=inventory.epoch;
        std::cout<<"PASS controlled process exited but pin persisted; exact reviewed release only, reader/draft lifetimes independent\n";
    }
    // Real crash after cache-only deletes/epoch bump but before COMMIT.
    child=::fork();require(child>=0,"GC fault fork");if(child==0){try{
        Copier c(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),c,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        static_cast<void>(e.fixture_collect_index_pages(current,inventory,roots,{roots[1].state.seq},true));::_exit(78);
    }catch(...){::_exit(79);}}
    require(::waitpid(child,&status,0)==child&&WIFEXITED(status)&&WEXITSTATUS(status)==77,"GC txn crash injection not reached");
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        Db check(root.reopen_child("journal-storage"),true);require(derived_pin_epoch(check)==epoch_before&&check.scalar("SELECT count(*) FROM derived_index_pages")==pages_before&&check.scalar("SELECT count(*) FROM derived_index_roots")==3&&read_sql_state(check)==current,"partial GC committed after crash");
        auto missing=roots;missing.erase(missing.begin()+1);denied([&]{static_cast<void>(e.fixture_collect_index_pages(current,inventory,missing,{roots[1].state.seq}));});
        auto gc=e.fixture_collect_index_pages(current,inventory,roots,{roots[1].state.seq});
        require(gc.removed_roots==1&&gc.removed_pages>0&&derived_pin_epoch(check)==epoch_before+1&&
            check.scalar("SELECT count(*) FROM derived_index_roots")==2&&check.scalar("SELECT count(*) FROM derived_index_pages")==pages_before-gc.removed_pages&&
            check.scalar("SELECT count(*) FROM versions")==versions_before&&read_sql_state(check)==current&&e.fixture_verified_index_pages(),"GC changed authority or retained pages");
        Statement unknown(check.get(),"SELECT payload FROM derived_index_pages WHERE hash=?");unknown.text(1,orphan);require(unknown.row()&&unknown.string(0,true)=="unknown private page"&&!unknown.row(),"unknown orphan swept");
        for(const auto& w:{roots.front(),roots.back()})require(verify_derived_index_root(check,w.state,w.prefix_digest,w.pages),"active/history root lost page");
        denied([&]{static_cast<void>(e.fixture_collect_index_pages(current,inventory,roots,{roots[1].state.seq}));});
        require(e.undo(1,"owner")&&read_text(live,paths.back())=="before"&&read_text(live,paths.front())=="after-B"&&read_text(live,"ordinary")=="kept"&&e.version_count()==versions_before,"version/ordinary affected by cache GC");
        std::cout<<"PASS GC crash rolled back pages and epoch; retired "<<gc.removed_pages<<" unshared pages, current/history/unknown and original versions preserved; exact undo works\n";
    }
}
void sqlite_index_pages_case(){
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    std::vector<Path> paths;for(unsigned i=100;i<131;++i){auto path="source-"+std::to_string(i)+".txt";write_new(live,path,"before");paths.push_back(path);}
    write_new(live,"ordinary.txt","ordinary output");Copier copy(true);
    U64 pages_before_fault=0,roots_before_fault=0;SqlState state_before_fault;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,paths,root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        auto initial=e.fixture_index_head();auto first=e.fixture_publish_index_pages(initial);
        require(first.added_pages==31&&first.root_pages==31&&e.fixture_verified_index_pages(),"initial cache page projection");
        auto view=e.begin(Intent::Typed);view.replace(paths.back(),"after");require(e.commit(e.seal(view),"executor")==1,"actual terminal commit");
        require(!e.fixture_verified_index_pages(),"stale cache accepted after authoritative commit");
        bool refused=false;try{static_cast<void>(e.fixture_publish_index_pages(initial));}catch(const std::exception&){refused=true;}require(refused,"stale cache CAS accepted");
        auto current=e.fixture_index_head();auto next=e.fixture_publish_index_pages(current);
        require(next.added_pages==5&&next.root_pages==31&&e.fixture_verified_index_pages()&&e.generation()==1,"one-key cache pages not shared");
        require(e.fixture_publish_index_pages(current).added_pages==0,"immutable page replay not idempotent");
        Db reader(root.reopen_child("journal-storage"),true);
        require(read_sql_state(reader)==current&&reader.scalar("SELECT count(*) FROM frames")==3&&reader.scalar("SELECT count(*) FROM versions")==32,"cache altered authoritative state");
        std::cout<<"PASS same SQLite journal: 31 initial pages, 5 novel pages for one changed exact head; no new authority event\n";
        auto noop=e.begin(Intent::Typed);require(!e.commit(e.seal(noop),"no-file-effect"),"unexpected no-op commit");
        auto event=e.fixture_index_head();require(event.generation==current.generation&&event.seq>current.seq&&!e.fixture_verified_index_pages(),"same generation changed prefix not fenced");
        refused=false;try{static_cast<void>(e.fixture_publish_index_pages(current));}catch(const std::exception&){refused=true;}require(refused,"same-generation old seq accepted");
        require(e.fixture_publish_index_pages(event).added_pages==0&&e.fixture_verified_index_pages(),"prefix-only checkpoint needs no data pages");
        pages_before_fault=reader.scalar("SELECT count(*) FROM derived_index_pages");roots_before_fault=reader.scalar("SELECT count(*) FROM derived_index_roots");state_before_fault=read_sql_state(reader);
        std::cout<<"PASS exact journal sequence incl no-file event, stale CAS rejected, unchanged head added zero pages\n";
    }
    // Child really commits a typed file operation, THEN starts optional cache
    // txn and exits before its COMMIT. Cache must not undo durable operation.
    const auto pid=::fork();require(pid>=0,"derived fault fork");if(pid==0){try{
        Copier child_copy(true);Engine child(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),child_copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto view=child.begin(Intent::Typed);view.replace(paths.front(),"committed by child");require(child.commit(child.seal(view),"child")!=std::nullopt,"child terminal failed");
        static_cast<void>(child.fixture_publish_index_pages(child.fixture_index_head(),true));::_exit(78);
    }catch(...){::_exit(79);}}
    int status=0;require(::waitpid(pid,&status,0)==pid&&WIFEXITED(status)&&WEXITSTATUS(status)==77,"derived fault not reached");
    U64 version_count=0;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        Db reader(root.reopen_child("journal-storage"),true);
        require(e.generation()==2&&!e.needs_recovery()&&read_text(live,paths.front())=="committed by child"&&read_text(live,"ordinary.txt")=="ordinary output"&&
            reader.scalar("SELECT count(*) FROM derived_index_pages")==pages_before_fault&&reader.scalar("SELECT count(*) FROM derived_index_roots")==roots_before_fault&&
            read_sql_state(reader).seq==state_before_fault.seq+2&&!e.fixture_verified_index_pages(),"cache fault masked authoritative commit or left partial root");
        auto retry=e.fixture_publish_index_pages(e.fixture_index_head());require(retry.added_pages==5&&e.fixture_verified_index_pages(),"cache retry after failure");
        version_count=e.version_count();std::cout<<"PASS interrupted cache transaction rolled back pages/root; actual file commit survived and cache rebuilt\n";
    }
    // Fault corrupts the disposable root page only after Engine closes, so
    // actual journal freshness remains independent. No cache-supplied deletion.
    {
        Db fault(root.reopen_child("journal-storage"));fault.exec("UPDATE derived_index_pages SET payload=zeroblob(8) WHERE hash=(SELECT root_hash FROM derived_index_roots ORDER BY seq DESC LIMIT 1)");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        require(!e.fixture_verified_index_pages()&&e.version_count()==version_count&&!e.needs_recovery(),"bad cache authorized or poisoned journal");
        bool refused=false;try{static_cast<void>(e.fixture_publish_index_pages(e.fixture_index_head()));}catch(const std::exception&){refused=true;}require(refused&&!e.needs_recovery(),"corrupt immutable page accepted or blocked authority");
        require(e.undo(1,"owner")&&read_text(live,paths.back())=="before"&&read_text(live,paths.front())=="committed by child", "cache affected actual exact undo");
        auto gc=e.collect_unreferenced();(void)gc;
        require(e.version_count()==version_count&&read_text(live,"ordinary.txt")=="ordinary output","cache corruption affected history or ordinary output");
        std::cout<<"PASS corrupt optional page cache miss; real independent undo/history/GC unaffected, ordinary output retained\n";
    }
}
void sqlite_read_concurrency_case() {
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));
    static_cast<void>(root.child("journal-storage"));
    write_new(live,"a.txt","before-a");
    Copier copy(true);
    Engine engine(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
        copy,{"a.txt"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
    auto store=root.reopen_child("journal-storage");
    Db reader(store,true);
    reader.exec("BEGIN");auto before=read_sql_state(reader);
    require(before.seq==1 && before.generation==0 && before.pending==0,"reader baseline");
    bool writer_refused=false;
    try {
        Engine duplicate(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),
            copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
    }catch(const std::exception&){writer_refused=true;}
    require(writer_refused,"duplicate host FS publisher admitted");
    auto view=engine.begin(Intent::Typed);view.replace("a.txt","after-a");
    require(engine.commit(engine.seal(view),"executor")==1,"WAL writer blocked by read snapshot");
    require(read_sql_state(reader)==before,"WAL reader snapshot changed");
    reader.exec("COMMIT");
    auto current=read_sql_state(reader);
    require(current.seq==3&&current.generation==1&&!current.pending,"reader didn't observe committed state");
    require(reader.scalar("SELECT count(*) FROM frames")==3&&reader.scalar("SELECT count(*) FROM versions")==2,
            "indexed SQL rows missing");
    // Test-only noncooperating writer bypassing lock changes database CAS
    // seed. Engine must reject intent before first live rename.
    auto v=engine.begin(Intent::Typed);v.replace("a.txt","must not publish");
    auto pending=engine.seal(v);
    Db competitor(store);
    competitor.exec("UPDATE journal_state SET generation=generation+1 WHERE id=1");
    bool blocked=false;
    try{static_cast<void>(engine.commit(std::move(pending),"stale"));}
    catch(const std::exception&){blocked=true;}
    require(blocked&&engine.needs_recovery()&&read_text(live,"a.txt")=="after-a",
            "sqlite generation CAS did not fence publication");
    std::cout<<"PASS SQLite WAL snapshot overlapping writer, exclusive host lease, indexed version rows, stale CAS blocked\n";
}
#endif
void run(bool force_copy, bool small=false) {
    auto started = std::chrono::steady_clock::now();
    Fixture fixture;
    auto root = fixture.get();
    auto live = root.child("live");
    auto views = root.child("views");
    auto versions = root.child("versions");
    Copier copier(force_copy);
    std::vector<Path> paths{
        "input.txt", "source.txt", "target.txt", "notes.txt", "execstate.txt", ".venv/dep.bin"
    };
    write_new(live, "input.txt", "old input");
    write_new(live, "source.txt", "original source");
    write_new(live, "target.txt", "original target");
    write_new(live, "notes.txt", "notes baseline");
    write_new(live, "execstate.txt", "old existing state");
    std::string binary((small?64:4096) * 1024, '\0');
    for (std::size_t i = 0; i < binary.size(); ++i) binary[i] = static_cast<char>((i * 31 + 17) & 0xff);
    write_new(live, ".venv/dep.bin", binary);
    {
        auto f = live.open(".venv/dep.bin", true);
        require(f.has_value(), "dependency fixture missing");
        auto m = metadata(*f); m.mode = 0700; m.modified = {1'700'000'123, 42'000};
        apply_metadata(*f, m);
        checked(::fsync(f->get()), "fsync dependency metadata");
    }
    // 64 untouched dependencies; these are created and sealed ONCE.
    // Opening views must not repeatedly materialize or scan payload bytes.
    const unsigned dep_count=small?4:64;
    const std::string small_dep((small?16:256) * 1024, 'd');
    for (unsigned i = 0; i < dep_count; ++i) {
        Path p = "node_modules/pkg-" + std::to_string(i) + ".bin";
        write_new(live, p, small_dep);
        paths.push_back(p);
    }
    auto original_dependency = metadata(*live.open(".venv/dep.bin"));
    Engine engine(std::move(live), std::move(views), std::move(versions), copier, paths);
    require(engine.version_count() == paths.size(), "baseline must contain only protected files");

    // Opening twin logical views copies no data, even on ext4 fallback.
    const auto before_views = copier.stats.logical_bytes;
    auto a = engine.begin(Intent::Typed);
    auto stale = engine.begin(Intent::Typed);
    require(copier.stats.logical_bytes == before_views && a.overlay_rows() == 0
        && stale.overlay_rows() == 0, "begin eagerly copied lower files");
    require(a.read(".venv/dep.bin") == binary && stale.read(".venv/dep.bin") == binary,
        "logical lower read differs");
    auto edited_binary = binary;
    edited_binary[4096] ^= 0x7f;
    a.replace(".venv/dep.bin", edited_binary);
    auto after_copyup = copier.stats.logical_bytes;
    a.rename("source.txt", "target.txt"); // typed rename aliases lower version
    a.erase("input.txt"); // tombstone
    a.create("explicit.txt", "explicitly created by a typed operation");
    require(copier.stats.logical_bytes == after_copyup && after_copyup-before_views == binary.size(),
        "rename/delete/create unexpectedly materialized lower");
    require(stale.read(".venv/dep.bin") == binary && stale.read("target.txt") == "original target"
        && read_text(engine.live(), ".venv/dep.bin") == binary,
        "upper must not mutate sibling or live base");
    auto pending_close = engine.begin(Intent::Typed);
    pending_close.replace("notes.txt", "old paused edit");
    const auto paused_checkpoint = engine.save(std::move(pending_close));
    const auto checkpoint = engine.save(std::move(a));
    const auto checkpoint_bytes = checkpoint.manifest.size();
    auto reopened = engine.reopen(SavedView(checkpoint));
    require(reopened.read(".venv/dep.bin") == edited_binary && reopened.read("target.txt") == "original source"
        && !reopened.exists("input.txt") && reopened.exists("explicit.txt"),
        "verified reopened view lost overlay");
    const auto pre_a_count = engine.version_count();
    auto sealed = engine.seal(reopened, {"explicit.txt"});
    require(sealed.changes.size() == 5, "typed operation must include delete, source+overwritten target, dependency and explicit create");
    require(engine.version_count() == pre_a_count + 2, "lower rename must reuse version; two new post images");
    auto op_a = engine.commit(std::move(sealed), "executor-A");
    require(op_a.has_value(), "typed commit failed");
    require(!engine.live().open("input.txt") && !engine.live().open("source.txt")
        && read_text(engine.live(), "target.txt") == "original source"
        && read_text(engine.live(), ".venv/dep.bin") == edited_binary
        && read_text(engine.live(), "explicit.txt") == "explicitly created by a typed operation",
        "typed commit post images");
    bool stale_checkpoint = false;
    try { static_cast<void>(engine.reopen(SavedView(checkpoint))); }
    catch (const std::exception&) { stale_checkpoint = true; }
    require(stale_checkpoint, "committed checkpoint replay accepted");
    stale_checkpoint = false;
    try { static_cast<void>(engine.reopen(SavedView(paused_checkpoint))); }
    catch (const std::exception&) { stale_checkpoint = true; }
    require(stale_checkpoint && read_text(engine.live(), "notes.txt") == "notes baseline",
            "unconsumed stale checkpoint resurrected previous generation");
    auto damaged = engine.begin(Intent::Typed);
    damaged.replace("notes.txt", "pending local edit");
    auto damage_checkpoint = engine.save(std::move(damaged));
    engine.fixture_corrupt_saved_upper(damage_checkpoint);
    bool drift_rejected = false;
    try { static_cast<void>(engine.reopen(std::move(damage_checkpoint))); }
    catch (const std::exception&) { drift_rejected = true; }
    require(drift_rejected && read_text(engine.live(), "notes.txt") == "notes baseline",
            "changed saved upper accepted");

    auto changed_dependency = metadata(*engine.live().open(".venv/dep.bin"));

    // A view captured before another actor's commit cannot overwrite the
    // new generation, even if the privately modified path is disjoint.
    stale.replace("notes.txt", "stale attempted change");
    auto before_stale_versions = engine.version_count();
    require(!engine.commit(engine.seal(stale), "executor-stale")
        && engine.version_count() == before_stale_versions, "stale base must conflict without retained post-image");
    require(read_text(engine.live(), "notes.txt") == "notes baseline", "conflict changed live file");
    auto b = engine.begin(Intent::Typed);
    b.replace("notes.txt", "independent committed notes");
    require(engine.commit(engine.seal(b), "executor-B").has_value(), "independent typed change");

    const auto before_undo = engine.version_count();
    require(engine.undo(*op_a, "owner"), "typed undo should preserve disjoint later state");
    require(read_text(engine.live(), "input.txt") == "old input"
        && read_text(engine.live(), "source.txt") == "original source"
        && read_text(engine.live(), "target.txt") == "original target"
        && !engine.live().open("explicit.txt")
        && read_text(engine.live(), ".venv/dep.bin") == binary
        && metadata(*engine.live().open(".venv/dep.bin")) == original_dependency
        && read_text(engine.live(), "notes.txt") == "independent committed notes",
        "undo must restore exact protected bytes and ordinary mode/mtime");
    require(engine.events().back().reversal_of == op_a
        && engine.events().back().operation != *op_a && engine.events().back().actor == "owner",
        "undo must retain its own operation/actor and original reference");
    require(engine.redo(*op_a, "owner"), "redo of same typed history");
    require(engine.events().back().reversal_of == op_a
        && engine.events().back().operation != *op_a, "redo event must link original");
    require(!engine.live().open("input.txt") && !engine.live().open("source.txt")
        && read_text(engine.live(), "target.txt") == "original source"
        && read_text(engine.live(), ".venv/dep.bin") == edited_binary
        && metadata(*engine.live().open(".venv/dep.bin")) == changed_dependency
        && engine.version_count() == before_undo, "redo must materialize old post images, not new versions or command execution");

    // Explicitly simulated execution: no external process is invoked. A
    // fixture counter proves Undo/Redo do not run the operation producer.
    unsigned executions = 0;
    auto simulated_exec = [&](View& view) {
        ++executions;
        view.replace("execstate.txt", "updated existing state");
        view.create("generated.bin", binary);
    };
    auto execution = engine.begin(Intent::ExecNet);
    simulated_exec(execution);
    auto history_before_exec = engine.history_bytes();
    auto versions_before_exec = engine.version_count();
    auto delta = engine.seal(execution);
    require(delta.changes.size() == 1 && engine.version_count() == versions_before_exec + 1,
        "ordinary generated output entered protected delta");
    require(engine.history_bytes() - history_before_exec == std::string_view("updated existing state").size(),
        "ordinary output bytes must not be in version history");
    auto exec_id = engine.commit(std::move(delta), "executor-C");
    require(exec_id.has_value(), "simulated execution failed");
    engine.ordinary_output(execution, "generated.bin");
    require(engine.undo(*exec_id, "reviewer"), "undo protected exec state");
    require(read_text(engine.live(), "execstate.txt") == "old existing state"
        && read_text(engine.live(), "generated.bin") == binary, "undo damaged ordinary generated product");
    require(engine.redo(*exec_id, "reviewer") && executions == 1
        && read_text(engine.live(), "execstate.txt") == "updated existing state"
        && read_text(engine.live(), "generated.bin") == binary, "redo reran producer or altered output");

    auto no_change = engine.begin(Intent::ExecNet);
    no_change.create("only-output.txt", "ordinary output");
    auto prior_versions = engine.version_count();
    auto prior_bytes = engine.history_bytes();
    auto prior_gen = engine.generation();
    auto empty = engine.seal(no_change);
    require(empty.changes.empty(), "output-only turn has no protected changes");
    require(!engine.commit(std::move(empty), "executor-noop")
        && engine.events().back().state == "conversation_only"
        && engine.generation() == prior_gen
        && engine.version_count() == prior_versions && engine.history_bytes() == prior_bytes,
        "output-only turn must not create filesystem versions/generation");
    engine.ordinary_output(no_change, "only-output.txt");
    require(engine.version_count() == prior_versions
        && read_text(engine.live(), "only-output.txt") == "ordinary output", "ordinary result not preserved");

    // Unknown-read-set exec cannot be undone across newer generation
    // without a separate reviewed dependency protocol.
    auto later = engine.begin(Intent::Typed);
    later.replace("notes.txt", "branch generation");
    require(engine.commit(engine.seal(later), "executor-D").has_value(), "later typed action");
    require(!engine.undo(*exec_id, "owner"), "strict exec undo must conflict on unknown cross-generation dependency");

    // An undo followed by a new branch cannot blindly redo old history.
    require(engine.undo(*op_a, "owner"), "second typed undo");
    auto branch = engine.begin(Intent::Typed);
    branch.replace("notes.txt", "another branch");
    require(engine.commit(engine.seal(branch), "executor-E").has_value(), "branch commit");
    require(!engine.redo(*op_a, "owner")
        && read_text(engine.live(), "target.txt") == "original target", "stale redo resurrected old branch");

    // Safe regular-file policy rejects actual symlink/hardlink entries in a
    // private view; never follow or copy the pointed-to file.
    auto bad_link = engine.begin(Intent::ExecNet);
    bad_link.fixture_bad_link("source.txt", "target.txt", false);
    auto link_baseline=engine.version_count();
    bool rejected = false;
    try { static_cast<void>(engine.seal(bad_link)); } catch (const std::exception&) { rejected = true; }
    require(rejected && read_text(engine.live(), "source.txt") == "original source"
        && engine.version_count()==link_baseline, "symlink not rejected before retaining versions");
    auto bad_hardlink = engine.begin(Intent::ExecNet);
    bad_hardlink.fixture_bad_link("source.txt", "target.txt", true);
    rejected = false;
    try { static_cast<void>(engine.seal(bad_hardlink)); } catch (const std::exception&) { rejected = true; }
    require(rejected && read_text(engine.live(), "source.txt") == "original source", "hardlink not rejected");
    rejected = false;
    try { static_cast<void>(engine.live().open("../escape")); } catch (const std::exception&) { rejected = true; }
    require(rejected, "relative-path escape not rejected");

    // External mutation between preview and apply: compare every before
    // image before the first write, and leave all competing bytes alone.
    auto conflict = engine.begin(Intent::Typed);
    conflict.replace("source.txt", "AI wanted source");
    conflict.replace("notes.txt", "AI wanted notes");
    auto conflict_pending = engine.seal(conflict);
    auto lower_drift = engine.begin(Intent::Typed);
    const auto lower_drift_saved = engine.save(std::move(lower_drift));
    overwrite(engine.live(), "notes.txt", "competing editor");
    bool lower_drift_rejected = false;
    try { static_cast<void>(engine.reopen(SavedView(lower_drift_saved))); }
    catch (const std::exception&) { lower_drift_rejected = true; }
    require(lower_drift_rejected, "saved view accepted changed live lower despite equal generation");
    require(!engine.commit(std::move(conflict_pending), "executor-F")
        && read_text(engine.live(), "notes.txt") == "competing editor"
        && read_text(engine.live(), "source.txt") == "original source",
        "multi-path conflict partly published or overwrote editor");

    require(read_text(engine.live(), "node_modules/pkg-0.bin") == small_dep
        && read_text(engine.live(), "node_modules/pkg-"+std::to_string(dep_count-1)+".bin") == small_dep,
        "untouched dependency tree changed");
    // A view checkpoint occupies only bounded manifest metadata
    // (lower and upper identity receipts) not another dependency tree.
    std::cout << "view_opens=" << engine.view_stats().opens
              << " baseline_metadata_checks=" << engine.view_stats().baseline_checks
              << " copyups=" << engine.view_stats().copyups
              << " copyup_logical_bytes=" << engine.view_stats().copyup_bytes
              << " lower_reads=" << engine.view_stats().lower_reads
              << " untouched_dependency_bytes=" << static_cast<U64>(dep_count) * small_dep.size()
              << " checkpoint_manifest_bytes=" << checkpoint_bytes << '\n';
    const auto took = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now() - started).count();
    std::cout << "PASS: typed before/after, delete, overwrite rename, dependency view, exact mode/mtime, "
        "lazy isolation, checkpoint reopen/drift/replay, conflict, undo/redo, excluded ordinary product, conversation-only, link rejection\n"
        << "filesystem_type=0x" << std::hex << fixture.filesystem_type() << std::dec
        << " forced_copy=" << force_copy << " clone_attempts=" << copier.stats.attempted
        << " reflink_success=" << copier.stats.reflinked << " stream_copies=" << copier.stats.fallback
        << " userspace_copied_bytes=" << copier.stats.physical_bytes
        << " materialized_logical_bytes=" << copier.stats.logical_bytes << '\n'
        << "events=" << engine.events().size() << " protected_generation=" << engine.generation()
        << " history_versions=" << engine.version_count() << " history_logical_bytes=" << engine.history_bytes()
        << " simulated_execution_count=" << executions << " elapsed_ms=" << took << '\n';
    if (force_copy) require(copier.stats.attempted == 0 && copier.stats.fallback > 0, "forced fallback was not exercised");
    else require(copier.stats.attempted > 0, "reflink probe not attempted");
}
} // namespace

int main(int argc, char** argv) {
    try {
        // No path, process, script or network arguments are accepted. Only a
        // deterministic test mode for the copy fallback can be selected.
        if(argc==2 && std::string_view(argv[1])=="--existing-outputs-binary"){run_existing_outputs(JournalKind::Binary);return 0;}
        if(argc==2 && std::string_view(argv[1])=="--existing-outputs-sqlite"){
#ifdef WTE_WITH_SQLITE
            run_existing_outputs(JournalKind::Sqlite);return 0;
#else
            std::cerr<<"SQLite not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--storage-pressure-binary"){run_storage_pressure(JournalKind::Binary);return 0;}
        if(argc==2 && std::string_view(argv[1])=="--storage-pressure-sqlite"){
#ifdef WTE_WITH_SQLITE
            run_storage_pressure(JournalKind::Sqlite);return 0;
#else
            std::cerr<<"SQLite not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--native-deps-binary"){run_native_dependencies(JournalKind::Binary);return 0;}
        if(argc==2 && std::string_view(argv[1])=="--native-deps-sqlite"){
#ifdef WTE_WITH_SQLITE
            run_native_dependencies(JournalKind::Sqlite);return 0;
#else
            std::cerr<<"SQLite not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--native-effects-binary"){run_native_effects(JournalKind::Binary);return 0;}
        if(argc==2 && std::string_view(argv[1])=="--native-effects-sqlite"){
#ifdef WTE_WITH_SQLITE
            run_native_effects(JournalKind::Sqlite);return 0;
#else
            std::cerr<<"SQLite not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--parallel-merge-binary"){run_parallel_merge(JournalKind::Binary);return 0;}
        if(argc==2 && std::string_view(argv[1])=="--parallel-merge-sqlite"){
#ifdef WTE_WITH_SQLITE
            run_parallel_merge(JournalKind::Sqlite);return 0;
#else
            std::cerr<<"SQLite not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--fs-capability-only") {run_fs_capability();return 0;}
        if(argc==2 && std::string_view(argv[1])=="--typed-view-bridge-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_typed_view_bridge_case();sqlite_typed_view_read_scope_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--host-timeline-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_host_timeline_case();sqlite_host_timeline_recovery_case();sqlite_host_timeline_incomplete_projection_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--host-owner-recovery-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_host_owner_recovery_case(false);sqlite_host_owner_recovery_case(true);return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--host-no-effect-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_host_no_effect_witness_case();sqlite_host_no_effect_precommit_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--typed-host-driver-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_typed_host_driver_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--host-reversal-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_host_reversal_joint_case();sqlite_host_reversal_conflict_case(false,false);sqlite_host_reversal_conflict_case(true,false);sqlite_host_reversal_conflict_case(false,true);sqlite_host_reversal_existing_case();sqlite_host_reversal_fault_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--host-requests-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_host_mixed_case();sqlite_host_dependency_drift_case();sqlite_host_fault_case(Fault::BeforeSqliteCommit);sqlite_host_fault_case(Fault::AfterPrepare);sqlite_host_fault_case(Fault::AfterCommit);return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--index-pins-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_index_pin_gc_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--index-pages-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';sqlite_index_pages_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--recovery-sqlite") {
#ifdef WTE_WITH_SQLITE
            std::cout<<"SQLite runtime "<<sqlite3_libversion()<<'\n';
            run_recovery(JournalKind::Sqlite);
            crash_recovery_case(Fault::BeforeSqliteCommit,"",JournalKind::Sqlite);
            sqlite_read_concurrency_case();return 0;
#else
            std::cerr<<"SQLite journal not compiled; supply explicit headers and library\n";return 2;
#endif
        }
        if(argc==2 && std::string_view(argv[1])=="--recovery-only") {
            run_recovery();return 0;
        }
        if(argc==2 && (std::string_view(argv[1])=="--small" || std::string_view(argv[1])=="--small-force-copy")) {
            run(std::string_view(argv[1])=="--small-force-copy",true);return 0;
        }
        if (argc > 2 || (argc == 2 && std::string_view(argv[1]) != "--force-copy")) {
            std::cerr << "usage: wte_fixture [--force-copy|--small|--small-force-copy|--recovery-only|--recovery-sqlite|--index-pages-sqlite|--index-pins-sqlite|--host-requests-sqlite|--host-reversal-sqlite|--typed-host-driver-sqlite|--host-no-effect-sqlite|--host-owner-recovery-sqlite|--host-timeline-sqlite|--typed-view-bridge-sqlite|--fs-capability-only|--parallel-merge-binary|--parallel-merge-sqlite|--native-effects-binary|--native-effects-sqlite|--native-deps-binary|--native-deps-sqlite|--storage-pressure-binary|--storage-pressure-sqlite|--existing-outputs-binary|--existing-outputs-sqlite]\n"; return 2;
        }
        run(argc == 2);
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "FAIL: " << e.what() << '\n';
        return 1;
    }
}
