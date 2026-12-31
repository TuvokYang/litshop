// Optional RESEARCH cache over the exact same journal; not a second authority.
// Included inside wte namespace after actual SqlState, Wire, Head definitions.
struct DerivedPageSet {
    std::string root;
    std::map<std::string,std::string> pages;
};
using HeadIterator=std::map<Path,Head>::const_iterator;
std::string derived_page_walk(HeadIterator& walk,std::size_t n,DerivedPageSet& set){
    if(!n)return sha256_bytes("wte:index:empty:v1");
    auto left=derived_page_walk(walk,n/2,set);
    const auto& [path,head]=*walk++;
    // Real exact journal path and full native Stamp, not a truncated token.
    // Includes tombstone revision even when current version/physical stamp absent.
    Wire row;row.str("wte:index:node:v1");row.str(path);row.put(head.version.value_or(0));
    row.put(head.revision);put_optional_stamp(row,head.live);row.str(left);
    auto right=derived_page_walk(walk,n-n/2-1,set);row.str(right);row.put(n);
    auto hash=sha256_bytes(row.bytes);
    auto [it,inserted]=set.pages.emplace(hash,row.bytes);require(inserted||it->second==row.bytes,"derived page collision");return hash;
}
DerivedPageSet derive_pages_from_verified_heads(const std::map<Path,Head>& heads){
    require(heads.size()<=4096,"derived fixture size bound");DerivedPageSet set;auto walk=heads.begin();
    set.root=derived_page_walk(walk,heads.size(),set);require(walk==heads.end(),"incomplete derived tree");return set;
}
struct DerivedStoreStats {U64 added_pages{},root_pages{};};
// All frame bytes incl no-filesystem events, scoped by existing physical journal
// storage identity. Prototype recomputes every prefix (bounded in fixture).
// This is an integrity commitment, not a signature or owner authorization.
std::string derive_prefix_digest(Db& db,const SqlState& state,std::pair<dev_t,ino_t> journal_identity){
    Wire digest;digest.str("wte:journal:prefix:v1");digest.put(static_cast<U64>(journal_identity.first));digest.put(static_cast<U64>(journal_identity.second));
    digest.put(state.seq);digest.put(state.generation);digest.put(state.pending);digest.put(state.last);digest.put(state.bytes);
    Statement q(db.get(),"SELECT seq,payload,crc FROM frames WHERE seq<=? ORDER BY seq");q.integer(1,state.seq);U64 sequence=0;
    while(q.row()){
        require(++sequence==q.number(0)&&sequence<=state.seq&&sequence<=FILE_LIMIT/24,"derived journal sequence mismatch");
        auto payload=q.string(1,true);require(crc32(payload)==q.number(2),"derived journal frame CRC mismatch");
        digest.put(sequence);digest.str(sha256_bytes(payload));
        require(digest.bytes.size()<=FILE_LIMIT,"derived prefix digest bound");
    }
    require(sequence==state.seq,"derived journal prefix incomplete");return sha256_bytes(digest.bytes);
}
void create_derived_index_schema(Db& db){
    db.exec("CREATE TABLE IF NOT EXISTS derived_index_pages(hash TEXT PRIMARY KEY CHECK(length(hash)=64), payload BLOB NOT NULL) STRICT;"
        "CREATE TABLE IF NOT EXISTS derived_index_roots(seq INTEGER PRIMARY KEY,generation INTEGER NOT NULL,pending INTEGER NOT NULL,"
        "last_operation INTEGER NOT NULL,logical_bytes INTEGER NOT NULL,prefix_digest TEXT NOT NULL CHECK(length(prefix_digest)=64),"
        "root_hash TEXT NOT NULL CHECK(length(root_hash)=64)) STRICT;"
        "CREATE TABLE IF NOT EXISTS derived_pin_state(id INTEGER PRIMARY KEY CHECK(id=1),epoch INTEGER NOT NULL CHECK(epoch>=0)) STRICT;"
        "INSERT INTO derived_pin_state VALUES(1,0) ON CONFLICT(id) DO NOTHING;"
        "CREATE TABLE IF NOT EXISTS derived_root_pins(pin_id TEXT PRIMARY KEY,kind INTEGER NOT NULL CHECK(kind BETWEEN 1 AND 4),"
        "root_seq INTEGER NOT NULL,root_hash TEXT NOT NULL CHECK(length(root_hash)=64)) STRICT;");
}
bool verify_derived_index_root(Db& db,const SqlState& expected,const std::string& digest,const DerivedPageSet& pages){
    // Independent commitment comes from current *authoritatively replayed*
    // Engine heads (recomputed here). Neither root row nor hash keys authenticate
    // themselves. A future cold accelerator needs same-authority root binding.
    Statement anchor(db.get(),"SELECT generation,pending,last_operation,logical_bytes,prefix_digest,root_hash FROM derived_index_roots WHERE seq=?");
    anchor.integer(1,expected.seq);
    if(!anchor.row()||anchor.number(0)!=expected.generation||anchor.number(1)!=expected.pending||
        anchor.number(2)!=expected.last||anchor.number(3)!=expected.bytes||anchor.string(4)!=digest||anchor.string(5)!=pages.root||anchor.row())return false;
    for(const auto& [hash,payload]:pages.pages){
        Statement page(db.get(),"SELECT payload FROM derived_index_pages WHERE hash=?");page.text(1,hash);
        if(!page.row()||page.string(0,true)!=payload||page.row())return false;
    }
    return true;
}

// Host-only research proof. These independent witnesses are captured from
// actual Engine projection after verified authority/cache publication, NOT read
// from a cache row and adopted as trust. They retain the full expected page set
// in the tiny fixture. Real cross-process restart without trusted witnesses
// fails closed; no TTL, PID-name guessing, or arbitrary version deletion.
struct DerivedRootWitness {SqlState state;std::string prefix_digest;DerivedPageSet pages;};
enum class DerivedPinKind : U64 {Process=1,Reader=2,Draft=3,History=4};
struct DerivedPin {
    std::string id;DerivedPinKind kind;U64 root_seq;std::string root_hash;
    bool operator==(const DerivedPin&)const=default;
};
struct DerivedPinInventory {U64 epoch;std::vector<DerivedPin> pins;bool complete=false;};
struct DerivedGcStats {U64 removed_roots{},removed_pages{},retained_pages{};};
U64 derived_pin_epoch(Db& db){return db.scalar("SELECT epoch FROM derived_pin_state WHERE id=1");}
std::vector<DerivedPin> read_derived_pins(Db& db){
    Statement q(db.get(),"SELECT pin_id,kind,root_seq,root_hash FROM derived_root_pins ORDER BY pin_id");std::vector<DerivedPin> pins;
    while(q.row()){
        DerivedPin p{q.string(0),static_cast<DerivedPinKind>(q.number(1)),q.number(2),q.string(3)};
        require(!p.id.empty()&&p.id.size()<=128&&static_cast<U64>(p.kind)>=1&&static_cast<U64>(p.kind)<=4&&p.root_seq&&hash_shape(p.root_hash)&&pins.size()<4096,"invalid derived pin");pins.push_back(std::move(p));
    }
    return pins;
}
void advance_derived_pin_epoch(Db& db,U64 expected){
    require(expected<static_cast<U64>(std::numeric_limits<sqlite3_int64>::max()),"derived pin epoch exhausted");
    Statement cas(db.get(),"UPDATE derived_pin_state SET epoch=epoch+1 WHERE id=1 AND epoch=?");cas.integer(1,expected);cas.done();
    require(sqlite3_changes(db.get())==1,"derived pin epoch CAS");
}
void verify_derived_inventory(Db& db,const DerivedPinInventory& expected){
    require(expected.complete&&derived_pin_epoch(db)==expected.epoch&&read_derived_pins(db)==expected.pins,"derived pin inventory unavailable or changed");
}
U64 verify_derived_page_closure(const DerivedPageSet& tree,const std::string& hash,U64 generation,
    std::set<std::string>& visited,unsigned depth,const std::optional<Path>& min={},const std::optional<Path>& max={}){
    if(hash==sha256_bytes("wte:index:empty:v1"))return 0;
    require(depth<=16&&visited.size()<4096&&hash_shape(hash)&&visited.insert(hash).second,"invalid derived page reachability");
    auto hit=tree.pages.find(hash);require(hit!=tree.pages.end()&&sha256_bytes(hit->second)==hash,"missing/damaged derived page");
    Wire row{hit->second};require(row.str()=="wte:index:node:v1","wrong derived page encoding");auto path=row.path();auto version=row.get(),revision=row.get();auto stamp=get_optional_stamp(row);auto left=row.str(),right=row.str();auto count=row.get();row.end();
    require((!min||*min<path)&&(!max||path<*max)&&revision<=generation&&(version>0)==stamp.has_value()&&(version>0||revision>0)&&count>0&&count<=4096,"invalid derived page head");
    auto l=verify_derived_page_closure(tree,left,generation,visited,depth+1,min,path),r=verify_derived_page_closure(tree,right,generation,visited,depth+1,path,max);
    require(count==l+r+1,"derived child count mismatch");return count;
}
void verify_derived_witness(Db& db,const DerivedRootWitness& witness,const SqlState& current,std::pair<dev_t,ino_t> identity){
    std::set<std::string> reached;require(verify_derived_page_closure(witness.pages,witness.pages.root,witness.state.generation,reached,0)==witness.pages.pages.size()&&reached.size()==witness.pages.pages.size(),"derived root incomplete or extra pages");
    require(!witness.state.pending&&witness.state.seq>0&&witness.state.seq<=current.seq&&witness.state.generation<=current.generation&&
        witness.state.bytes<=current.bytes&&witness.state.last<=current.last&&derive_prefix_digest(db,witness.state,identity)==witness.prefix_digest&&
        verify_derived_index_root(db,witness.state,witness.prefix_digest,witness.pages),"derived root witness changed or unverified");
}
DerivedGcStats collect_derived_page_rows(Db& db,const SqlState& current,const DerivedRootWitness& verified_current,
    const std::vector<DerivedRootWitness>& known_roots,const DerivedPinInventory& inventory,const std::set<U64>& retire,std::pair<dev_t,ino_t> identity){
    verify_derived_inventory(db,inventory);
    require(!retire.empty()&&known_roots.size()<=4096&&!retire.contains(current.seq)&&verified_current.state==current,"invalid derived GC review");
    std::map<U64,const DerivedRootWitness*> roots;
    for(const auto& root:known_roots){require(roots.emplace(root.state.seq,&root).second,"duplicate root witness");verify_derived_witness(db,root,current,identity);}
    auto current_w=roots.find(current.seq);require(current_w!=roots.end()&&current_w->second->state==current&&
        current_w->second->prefix_digest==verified_current.prefix_digest&&current_w->second->pages.root==verified_current.pages.root&&
        current_w->second->pages.pages==verified_current.pages.pages,"current root lacks independent verification");
    Statement rows(db.get(),"SELECT seq FROM derived_index_roots ORDER BY seq");std::set<U64> persisted;while(rows.row())require(persisted.size()<4096&&persisted.insert(rows.number(0)).second,"derived root inventory exceeded");
    require(persisted.size()==roots.size()&&std::all_of(persisted.begin(),persisted.end(),[&](U64 seq){return roots.contains(seq);}),"unknown root witness; GC held");
    for(const auto& pin:inventory.pins){auto root=roots.find(pin.root_seq);require(root!=roots.end()&&root->second->pages.root==pin.root_hash&&!retire.contains(pin.root_seq),"pinned or unverified root cannot retire");}
    for(U64 seq:retire)require(roots.contains(seq),"unknown retired root");
    // Full independent page sets in this proof encode exact verified root
    // closure. No use of mutable refcount or cache-owned adjacency alone.
    std::set<std::string> kept;std::map<std::string,std::string> candidates;
    for(const auto& [seq,w]:roots){
        for(const auto& [hash,payload]:w->pages.pages){
            if(!retire.contains(seq))kept.insert(hash);
            else {auto [hit,ok]=candidates.emplace(hash,payload);require(ok||hit->second==payload,"candidate page collision");}
        }
    }
    DerivedGcStats stats{0,0,kept.size()};
    for(U64 seq:retire){auto* root=roots.at(seq);Statement del(db.get(),"DELETE FROM derived_index_roots WHERE seq=? AND prefix_digest=? AND root_hash=?");
        del.integer(1,seq);del.text(2,root->prefix_digest);del.text(3,root->pages.root);del.done();require(sqlite3_changes(db.get())==1,"derived root GC changed");++stats.removed_roots;}
    for(const auto& [hash,payload]:candidates)if(!kept.contains(hash)){
        // No enumeration/removal of unknown orphan pages or protected bytes.
        Statement del(db.get(),"DELETE FROM derived_index_pages WHERE hash=? AND payload=?");del.text(1,hash);del.blob(2,payload);del.done();
        require(sqlite3_changes(db.get())==1,"derived page GC changed");++stats.removed_pages;
    }
    advance_derived_pin_epoch(db,inventory.epoch); // consume exact maintenance review
    return stats;
}
