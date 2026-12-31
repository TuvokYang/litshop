// Research-only Linux fixture. No API accepts an existing workspace, command,
// external path, driver, network endpoint, or credential. See README.md.
#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <functional>
#include <iostream>
#include <limits>
#include <map>
#include <optional>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#if !defined(__linux__)
#error "This research fixture has only a Linux implementation; do not claim native Windows/macOS support."
#endif
#include <fcntl.h>
#include <linux/fs.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <unistd.h>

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
        return Root(Fd(checked(::openat(p.dir.get(), p.name.c_str(),
            O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC), "reopen fixture directory")));
    }
    std::pair<dev_t, ino_t> identity() const {
        auto s = stat_fd(fd_);
        return {s.st_dev, s.st_ino};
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
struct CopyStats { U64 attempted{}, reflinked{}, fallback{}, physical_bytes{}, logical_bytes{}; };
class Copier {
    bool force_copy_;
public:
    CopyStats stats;
    explicit Copier(bool force_copy) : force_copy_(force_copy) {}
    void duplicate(const Fd& src, const Fd& dst) {
        auto before = stamp(src);
        auto out = stamp(dst);
        require(before.dev == out.dev && before.ino != out.ino
            && out.size == 0 && before.size >= 0, "destination must be a fresh independent inode");
        bool clone = false;
        if (!force_copy_) {
            ++stats.attempted;
            if (::ioctl(dst.get(), FICLONE, src.get()) == 0) {
                clone = true;
                ++stats.reflinked;
            } else {
                // Only known unsupported combinations fall back. Disk-full,
                // I/O and other failures must not masquerade as success.
                int e = errno;
                require(e == EOPNOTSUPP || e == ENOTTY || e == EINVAL ||
                        e == EXDEV || e == ENOSYS, "FICLONE failed beyond supported fallback");
            }
        }
        if (!clone) {
            ++stats.fallback;
            checked(::ftruncate(dst.get(), 0), "reset failed clone");
            std::array<char, 64 * 1024> buffer{};
            for (off_t off = 0; off < before.size;) {
                auto n = static_cast<std::size_t>(std::min<off_t>(before.size - off, buffer.size()));
                require(read_at(src, buffer.data(), n, off) == n, "source changed during copy");
                write_all(dst, buffer.data(), n);
                off += static_cast<off_t>(n);
                stats.physical_bytes += n; // userspace copied bytes, not device allocation
            }
        }
        checked(::fsync(dst.get()), "fsync cloned or copied bytes");
        require(stamp(src) == before && bytes_equal(src, dst), "copy verification failed");
        stats.logical_bytes += static_cast<U64>(before.size);
    }
};
using VersionId = U64;
using VersionRef = std::optional<VersionId>;
struct Version { Metadata metadata; Stamp sealed; };
class Versions {
    Root root_;
    Copier& copy_;
    std::map<VersionId, Version> entries_;
    static Path name(VersionId id) { return "v-" + std::to_string(id); }
public:
    Versions(Root root, Copier& copy) : root_(std::move(root)), copy_(copy) {}
    VersionId capture(const Fd& source) {
        auto id = static_cast<U64>(entries_.size()) + 1;
        auto m = metadata(source);
        auto out = root_.create(name(id));
        copy_.duplicate(source, out);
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
        auto out = target.create(path);
        copy_.duplicate(source, out);
        apply_metadata(out, entries_.at(id).metadata);
        checked(::fsync(out.get()), "fsync materialized version");
        target.flush_parent(path);
        require(equal(id, target.open(path)), "materialized file differs");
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
};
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
    friend class Engine;
    Slot resolve(const Path& p) const {
        require(versions_ != nullptr, "view is closed");
        static_cast<void>(components(p));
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
    U64 base;
    Intent intent;
    std::map<Path, Head> expected;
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
    std::map<Path, Stamp> upper_stamps;
    std::string manifest;
};
struct Pending {
    U64 base;
    Intent intent;
    std::vector<Delta> changes;
};
struct Operation {
    U64 id;
    Intent intent;
    U64 committed_generation;
    std::vector<Delta> changes;
    bool undone = false;
    U64 undo_generation = 0;
};
struct Event {
    U64 operation, generation;
    std::string actor, action, state;
    std::optional<U64> reversal_of;
    std::chrono::system_clock::time_point at;
};
class Engine {
    Root live_;
    Root views_;
    Versions versions_;
    Copier& copy_;
    ViewStats view_stats_;
    std::map<Path, Head> heads_;
    std::map<U64, Operation> originals_;
    std::vector<Event> events_;
    U64 generation_ = 0, next_view_ = 0, next_operation_ = 0, next_stage_ = 0;
    bool recovery_required_ = false;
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
    void event(U64 id, std::string_view actor, std::string_view action, std::string_view state,
               std::optional<U64> reversal_of = std::nullopt) {
        events_.push_back({id, generation_, std::string(actor), std::string(action), std::string(state),
                           reversal_of, std::chrono::system_clock::now()});
    }
    bool validate(const std::vector<Delta>& changes) const {
        return std::all_of(changes.begin(), changes.end(),
            [&](const Delta& d) { return still(d.path, d.before); });
    }
    static Path stage_name(const Path& path, U64 id) {
        auto s = path.rfind('/');
        return (s == std::string::npos ? "" : path.substr(0, s + 1)) + ".wte-stage-" + std::to_string(id);
    }
    bool apply(U64 id, const std::vector<Delta>& changes, std::string_view actor, std::string_view action,
               std::optional<U64> reversal_of = std::nullopt) {
        if (recovery_required_ || !validate(changes)) { event(id, actor, action, "conflict", reversal_of); return false; }
        std::map<Path, Path> staged;
        auto discard = [&] {
            for (const auto& [target, temporary] : staged) {
                static_cast<void>(target);
                if (live_.open(temporary)) live_.erase(temporary);
            }
        };
        // Pre-materialize all post images before any live mutation. This
        // can fail without pretending that a partial commit succeeded.
        try {
            for (const auto& d : changes) if (d.after) {
                Path temporary = stage_name(d.path, ++next_stage_);
                // Stage identity entered only after successful exclusive
                // create/materialize. Any remaining private fixture partial
                // file on I/O failure is intentionally not advertised.
                versions_.materialize(*d.after, live_, temporary);
                staged.emplace(d.path, temporary);
            }
            if (!validate(changes)) { discard(); event(id, actor, action, "conflict", reversal_of); return false; }
        } catch (...) {
            discard();
            event(id, actor, action, "prepare_failed", reversal_of);
            throw;
        }
        event(id, actor, action, "prepared", reversal_of); // in-memory intent, NOT durable crash journal
        bool began = false;
        try {
            for (const auto& d : changes) {
                // This prototype has a single cooperating publisher and no
                // concurrent writer. Recheck immediately before mutation.
                if (!still(d.path, d.before)) {
                    if (!began) { discard(); event(id, actor, action, "conflict", reversal_of); return false; }
                    throw std::runtime_error("path changed after publication began");
                }
                began = true;
                if (d.after) live_.rename_file(staged.at(d.path), d.path);
                else live_.erase(d.path);
                require(versions_.equal(d.after, live_.open(d.path)), "post image differs");
                heads_[d.path] = Head{d.after, current(d.path)};
            }
            ++generation_;
            event(id, actor, action, "committed", reversal_of);
            return true;
        } catch (...) {
            recovery_required_ = true;
            event(id, actor, action, "recovery_required", reversal_of);
            throw; // no false commit, no improvised re-execution or rollback
        }
    }
public:
    Engine(Root live, Root views, Root versions, Copier& copier, const std::vector<Path>& initial)
        : live_(std::move(live)), views_(std::move(views)),
          versions_(std::move(versions), copier), copy_(copier) {
        for (const auto& path : initial) {
            auto f = live_.open(path);
            require(f.has_value(), "initial protected file missing");
            heads_[path] = Head{versions_.capture(*f), stamp(*f)};
        }
    }
    const Root& live() const { return live_; }
    U64 generation() const { return generation_; }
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
        Path name = "view-" + std::to_string(++next_view_);
        auto tree = views_.child(name);
        ++view_stats_.opens;
        return View(std::move(tree), name, versions_, view_stats_, generation_, intent, heads_);
    }
    SavedView save(View&& view) {
        require(view.versions_ == &versions_ && view.base == generation_ && !recovery_required_,
                "checkpoint base no longer current");
        SavedView saved{view.directory_, view.upper_.identity(), view.base, view.next_blob_,
                        view.intent, view.expected, view.overlay_, {}, {}};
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
            manifest << "base " << path << ' ' << head.version.value_or(0);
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
        result.next_blob_ = saved.next_blob;
        return result;
    }
    void fixture_corrupt_saved_upper(const SavedView& saved) {
        auto tree = views_.reopen_child(saved.directory);
        require(tree.identity() == saved.root_identity && !saved.upper_stamps.empty(),
                "test needs an own known saved upper");
        overwrite(tree, saved.upper_stamps.begin()->first, "simulated upper drift");
    }
    Pending seal(View& view, const std::vector<Path>& explicit_creates = {}) {
        require(view.versions_ == &versions_, "inactive or unrelated view");
        require(explicit_creates.empty() || view.intent == Intent::Typed, "exec output cannot become typed create");
        Pending result{view.base, view.intent, {}};
        if (view.base != generation_ || recovery_required_) return result; // do not retain stale post images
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
        for (const auto& c : candidates)
            result.changes.push_back({c.path,c.before,c.upper_after ? VersionRef(versions_.capture(*c.upper_after)) : c.lower_after});
        return result;
    }
    std::optional<U64> commit(Pending&& p, std::string_view actor) {
        U64 id = ++next_operation_;
        if (p.base != generation_ || recovery_required_) { event(id, actor, "operation", "conflict"); return std::nullopt; }
        if (p.changes.empty()) { event(id, actor, "checkpoint", "conversation_only"); return std::nullopt; }
        if (!apply(id, p.changes, actor, "operation")) return std::nullopt;
        originals_.emplace(id, Operation{id, p.intent, generation_, std::move(p.changes)});
        return id;
    }
    bool undo(U64 original, std::string_view actor) {
        U64 id = ++next_operation_;
        auto& o = originals_.at(original);
        // Unknown exec read set: strict generation; typed fixture steps
        // may undo over unrelated changes only after exact path validation.
        if (o.undone || (o.intent == Intent::ExecNet && generation_ != o.committed_generation)) {
            event(id, actor, "undo", "conflict", original); return false;
        }
        std::vector<Delta> backwards;
        for (const auto& d : o.changes) backwards.push_back({d.path, d.after, d.before});
        if (!apply(id, backwards, actor, "undo", original)) return false;
        o.undone = true; o.undo_generation = generation_;
        return true;
    }
    bool redo(U64 original, std::string_view actor) {
        U64 id = ++next_operation_;
        auto& o = originals_.at(original);
        if (!o.undone || o.undo_generation != generation_) { event(id, actor, "redo", "conflict", original); return false; }
        if (!apply(id, o.changes, actor, "redo", original)) return false;
        o.undone = false; o.committed_generation = generation_;
        return true;
    }
    void ordinary_output(const View& view, const Path& name) {
        require(!heads_.contains(name) && !live_.open(name), "ordinary output cannot overwrite protected/live file");
        require(view.versions_ == &versions_, "inactive view");
        auto slot = view.resolve(name);
        require(slot.kind == Slot::Kind::Upper, "ordinary upper output missing");
        auto source = view.upper_file(slot);
        auto target = live_.create(name);
        copy_.duplicate(source, target);
        apply_metadata(target, metadata(source));
        checked(::fsync(target.get()), "fsync ordinary output");
        live_.flush_parent(name);
        // No version, operation, protected generation, or undo side effect.
    }
};
} // namespace wte

namespace {
using namespace wte;
void run(bool force_copy) {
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
    std::string binary(4 * 1024 * 1024, '\0');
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
    const std::string small_dep(256 * 1024, 'd');
    for (unsigned i = 0; i < 64; ++i) {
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
        && read_text(engine.live(), "node_modules/pkg-63.bin") == small_dep,
        "untouched dependency tree changed");
    // A view checkpoint occupies only bounded manifest metadata
    // (lower and upper identity receipts) not another dependency tree.
    std::cout << "view_opens=" << engine.view_stats().opens
              << " baseline_metadata_checks=" << engine.view_stats().baseline_checks
              << " copyups=" << engine.view_stats().copyups
              << " copyup_logical_bytes=" << engine.view_stats().copyup_bytes
              << " lower_reads=" << engine.view_stats().lower_reads
              << " untouched_dependency_bytes=" << 64ULL * small_dep.size()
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
        if (argc > 2 || (argc == 2 && std::string_view(argv[1]) != "--force-copy")) {
            std::cerr << "usage: wte_fixture [--force-copy]\n"; return 2;
        }
        run(argc == 2);
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "FAIL: " << e.what() << '\n';
        return 1;
    }
}
