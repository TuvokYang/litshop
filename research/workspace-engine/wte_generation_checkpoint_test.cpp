#include "wte_generation_checkpoint.hpp"
#include <filesystem>
#include <fstream>
#include <iostream>
#include <cstdlib>
#include <fcntl.h>
#include <sys/wait.h>
#include <unistd.h>

using namespace wte::index;
namespace fs=std::filesystem;
// Only internally created test paths. No arguments, external workspace, native
// file providers, database, execution or mount. Simulate journal authority in
// parent process; this file is merely the derived index cache, never a journal.
struct Fixture {
    fs::path dir;
    Fixture(){char name[]="/tmp/wte-index-cache-XXXXXX";auto* p=::mkdtemp(name);need(p!=nullptr,"fixture mkdir");dir=p;}
    ~Fixture(){std::error_code ec;fs::remove_all(dir,ec);}
    Fixture(const Fixture&)=delete;
    Fixture& operator=(const Fixture&)=delete;
    void write(std::string_view bytes,bool publish=true){
        auto path=dir/"staging";int fd=::open(path.c_str(),O_WRONLY|O_CREAT|O_TRUNC|O_CLOEXEC|O_NOFOLLOW,0600);need(fd>=0,"cache open");
        std::size_t at=0;while(at<bytes.size()){auto n=::write(fd,bytes.data()+at,bytes.size()-at);if(n<=0){::close(fd);throw std::runtime_error("cache write");}at+=static_cast<std::size_t>(n);}
        const bool synced=::fsync(fd)==0;const bool closed=::close(fd)==0;need(synced&&closed,"cache flush");
        if(publish){fs::rename(path,dir/"cache");int parent=::open(dir.c_str(),O_RDONLY|O_DIRECTORY|O_CLOEXEC|O_NOFOLLOW);
            need(parent>=0,"cache parent");const bool sync_parent=::fsync(parent)==0;::close(parent);need(sync_parent,"cache parent sync");}
    }
    std::string read()const{std::ifstream stream(dir/"cache",std::ios::binary);return {std::istreambuf_iterator<char>(stream),std::istreambuf_iterator<char>()};}
};
// Stand-in for an independently authenticated journal prefix, derived from the
// exact saved terminal stream + Init and namespace. Its digest is NOT obtained
// from checkpoint bytes. No new persistent journal, key or authority is added.
std::string prefix_seal(const std::string& journal,const std::vector<std::pair<Key,Head>>& initial,const std::vector<Terminal>& frames,std::size_t count,U64 sequence){
    CacheWriter w;w.text(journal);w.u64(sequence);w.u64(initial.size());for(const auto& [key,h]:initial){w.u64(key);w.u64(h.version.value_or(0));w.u64(h.revision);w.u64(h.stamp);}
    w.u64(count);for(std::size_t i=0;i<count;++i){const auto& t=frames.at(i);w.u64(t.operation);w.u64(t.base);w.u64(t.generation);w.u64(t.original_base);w.text(t.actor);w.u64(t.changes.size());
        for(const auto& c:t.changes){const auto& d=c.delta;w.u64(d.key);w.u64(d.ledger_before.has_value());if(d.ledger_before){const auto& h=*d.ledger_before;w.u64(h.version.value_or(0));w.u64(h.revision);w.u64(h.stamp);}w.u64(d.operation_before.value_or(0));w.u64(d.operation_after.value_or(0));w.u64(static_cast<U64>(d.kind));w.u64(c.actual_stamp);}}
    return wte::proof::sha256_bytes(w.bytes);
}
VerifiedPrefix checked_prefix(const CheckpointWitness& witness,const std::string& journal,const std::vector<std::pair<Key,Head>>& init,const std::vector<Terminal>& terminal){
    need(witness.journal_id==journal&&witness.generation<=terminal.size()&&witness.prefix_seal==prefix_seal(journal,init,terminal,static_cast<std::size_t>(witness.generation),witness.sequence),"unverified authoritative prefix");
    // Actual journal authority separately validates history and returns retained
    // refs incl pending/recovery. This model derives committed history from
    // saved verified terminal facts without constructing old AVL roots.
    VerifiedPrefix checked{witness,{}};for(const auto& [key,h]:init){(void)key;checked.retained_history.insert(h.version.value());}
    for(std::size_t i=0;i<witness.generation;++i)for(const auto& c:terminal.at(i).changes){if(c.delta.operation_before)checked.retained_history.insert(*c.delta.operation_before);if(c.delta.operation_after)checked.retained_history.insert(*c.delta.operation_after);}
    return checked;
}
int main(){try{
    need(wte::proof::sha256_bytes("abc")=="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad","SHA fixture");
    std::vector<std::pair<Key,Head>> initial;for(U64 k=1;k<=512;++k)initial.push_back({k,{k,0,k}});
    GenerationIndex live(initial);std::vector<Terminal> frames;
    auto commit=[&](Key key,Version after,ChangeKind kind=ChangeKind::Tracked,Version reviewed_before={}){
        auto actor=live.begin("fixture actor");auto h=actor.read(key);actor.write(key,kind==ChangeKind::ReviewedExisting?reviewed_before:(h?h->version:Version{}),after,kind);
        auto p=live.prepare(actor,3+frames.size()*2);need(p.has_value(),"fixture prepare");Terminal t{p->operation,p->base,p->base+1,p->original_base,p->actor,{}};
        t.changes.push_back({p->changes.front(),after?100'000+t.operation:0});need(live.publish_verified(std::move(*p),t),"fixture terminal");frames.push_back(t);
    };
    for(U64 i=0;i<128;++i)commit(i%7+1,10'000+i);
    commit(9000,20'001,ChangeKind::ReviewedExisting,20'000);commit(9000,{});
    CheckpointWitness witness{"research-journal-A",{}, {},1+3*frames.size(),live.generation(),frames.back().operation};
    witness.prefix_seal=prefix_seal(witness.journal_id,initial,frames,frames.size(),witness.sequence);
    auto bytes=CheckpointCodec::encode(live,witness);witness.payload_sha256=wte::proof::sha256_bytes(bytes);
    Fixture fixture;fixture.write(bytes);need(fixture.read()==bytes,"actual checkpoint persists");
    // More verified terminal facts exist after the saved prefix. They update
    // the cached tree via the same projection, without changing the old image.
    commit(9000,20'001);commit(1,30'001);
    auto prefix=checked_prefix(witness,"research-journal-A",initial,frames);
    auto cold=rebuild_verified(initial,frames),warm=rebuild_verified(initial,frames,fixture.read(),&prefix);
    auto same=[&](const RebuiltIndex& r){
        need(r.index.generation()==live.generation()&&r.index.retained_history()==live.retained_history(),"history or head generation mismatch");
        for(Key k=1;k<=512;++k)need(r.index.read(k)==live.read(k),"head mismatch");
        need(r.index.read(9000)==live.read(9000)&&!r.index.read(7000),"tombstone/reversal/ordinary mismatch");
    };
    same(cold);same(warm);need(warm.used_checkpoint&&!cold.used_checkpoint&&warm.index.allocated()<cold.index.allocated(),"cache did not accelerate projection");
    std::cout<<"PASS persistent cache + verified tail, cold root nodes="<<cold.index.allocated()<<" cached="<<warm.index.allocated()<<" bytes="<<bytes.size()<<'\n';
    auto miss=[&](std::string_view input,const VerifiedPrefix* p){auto result=rebuild_verified(initial,frames,input,p);need(!result.used_checkpoint,"bad cache accepted");same(result);};
    // Child exits after only staging a partial image. Existing published cache
    // remains usable; an actually torn published image also rebuilds. Not a
    // power-cut or filesystem-guarantee claim.
    pid_t child=::fork();need(child>=0,"fault fork");if(child==0){try{fixture.write(std::string_view(bytes).substr(0,87),false);::_exit(77);}catch(...){::_exit(78);}}
    int status=0;need(::waitpid(child,&status,0)==child&&WIFEXITED(status)&&WEXITSTATUS(status)==77,"fault child did not reach boundary");
    need(rebuild_verified(initial,frames,fixture.read(),&prefix).used_checkpoint,"partial staging displaced valid cache");
    fixture.write(std::string_view(bytes).substr(0,87));miss(fixture.read(),&prefix);
    auto corrupt=bytes;corrupt.back()^=1;fixture.write(corrupt);miss(fixture.read(),&prefix);
    fixture.write(bytes+"extra");miss(fixture.read(),&prefix);
    std::cout<<"PASS partial staging, published torn, bit corruption, trailing bytes -> safe cache miss\n";
    // A self-computed digest cannot establish the independent authoritative
    // binding. With no trusted witness or a different journal/sequence reject.
    miss(bytes,nullptr);auto wrong=prefix;wrong.witness.payload_sha256.clear();miss(bytes,&wrong);
    wrong=prefix;wrong.witness.journal_id="research-journal-B";miss(bytes,&wrong);
    wrong=prefix;++wrong.witness.sequence;miss(bytes,&wrong);
    wrong=prefix;wrong.witness.prefix_seal=std::string(64,'0');miss(bytes,&wrong);
    wrong=prefix;wrong.witness.last_operation+=1;miss(bytes,&wrong);
    bool refused=false;try{(void)checked_prefix(witness,"alternate-journal",initial,frames);}catch(const std::runtime_error&){refused=true;}need(refused,"wrong journal authority accepted");
    std::cout<<"PASS no independent binding, foreign prefix, wrong sequence/operation/digest rejected\n";
    // A cache with independent hash but structurally malformed payload is also
    // a miss (e.g. host bug). A cached history cannot replace authority history.
    wrong=prefix;wrong.retained_history.erase(512);miss(bytes,&wrong);
    auto invalid=bytes; // Last row: set key to impossible zero.
    for(std::size_t i=0;i<8;++i)invalid[invalid.size()-32+i]=0;
    wrong=prefix;wrong.witness.payload_sha256=wte::proof::sha256_bytes(invalid);miss(invalid,&wrong);
    auto invalid_frames=frames;invalid_frames.back().base=0;refused=false;
    try{(void)rebuild_verified(initial,invalid_frames,bytes,&prefix);}catch(const std::runtime_error&){refused=true;}need(refused,"cache hid authority replay error");
    auto changed_prefix=frames;changed_prefix.front().changes.front().actual_stamp+=1;refused=false;
    try{(void)checked_prefix(witness,"research-journal-A",initial,changed_prefix);}catch(const std::runtime_error&){refused=true;}need(refused,"old witness accepted after prefix drift");
    std::cout<<"PASS malformed bound payload, missing authoritative history, prefix drift and invalid tail fail safely\n";
    // GC uses the reopened shared authority history, current root and both
    // in-process and independently verified durable leases, not cache roots.
    DurableReachability durable{true,{40'001},{40'002},{40'003}};
    auto known=std::set<U64>{512,10'000,20'000,20'001,30'001,40'001,40'002,40'003,40'004,40'005};
    auto gc=inspect_verified_gc(warm.index,durable,{warm.index.pin()},known,{40'005});need(gc.collectable==std::set<U64>{40'004}&&gc.held_unknown==std::set<U64>{40'005},"collection lost pins/history");
    durable.complete=false;gc=inspect_verified_gc(warm.index,durable,{},known,{40'005});need(gc.collectable.empty()&&gc.held_unknown.contains(40'004),"unknown process/draft pin allowed GC");
    std::cout<<"PASS history + current + process + prepared + saved draft pins; unknown lease blocks GC\n";
    return 0;
}catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}}
