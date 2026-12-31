// Native file-effect research only. Never launches arbitrary programs,
// mounts, or enables MXC. The fixed child/descendant access the self-created
// private fixture through held Root FDs. Not an arbitrary-process sandbox.
struct TraceHint { Path path;std::uint32_t mask,cookie; }; // no PID; advisory
struct TraceSummary { bool available{},incomplete{};std::vector<TraceHint> hints; };
class FixtureTrace {
    Fd fd_;
    bool present_{},nested_scope_{};
public:
    explicit FixtureTrace(const Root& root,bool nested=false):fd_(::inotify_init1(IN_NONBLOCK|IN_CLOEXEC)),nested_scope_(nested) {
        if(fd_.get()>=0) {
            auto path=root.fixture_directory_path();
            int watch=::inotify_add_watch(fd_.get(),path.c_str(),
                IN_CREATE|IN_DELETE|IN_MODIFY|IN_ATTRIB|IN_CLOSE_WRITE|IN_MOVED_FROM|IN_MOVED_TO|IN_ONLYDIR);
            present_=watch>=0;
        }
    }
    void fixture_disable(){present_=false;fd_=Fd();}
    TraceSummary drain() {
        TraceSummary result{present_,!present_||nested_scope_,{}};
        if(!present_)return result;
        alignas(inotify_event) std::array<char,8192> buf{};
        while(true) {
            auto n=::read(fd_.get(),buf.data(),buf.size());
            if(n<0&&errno==EINTR)continue;
            if(n<0&&errno==EAGAIN)break;
            if(n<=0){result.incomplete=true;break;}
            std::size_t pos=0,len=static_cast<std::size_t>(n);
            while(pos<len) {
                if(len-pos<sizeof(inotify_event)){result.incomplete=true;return result;}
                auto* ev=reinterpret_cast<const inotify_event*>(buf.data()+pos);
                if(ev->len>len-pos-sizeof(inotify_event)){result.incomplete=true;return result;}
                if(ev->mask&(IN_Q_OVERFLOW|IN_IGNORED|IN_UNMOUNT|IN_ISDIR))result.incomplete=true;
                if(ev->len) {
                    auto count=strnlen(ev->name,ev->len);
                    if(count==ev->len||result.hints.size()>=1024){result.incomplete=true;return result;}
                    Path path(ev->name,count);
                    try{
                        require(components(path).size()==1,"unsafe hint");
                        result.hints.push_back({path,ev->mask,ev->cookie});
                    }catch(const std::exception&){result.incomplete=true;}
                }
                pos+=sizeof(inotify_event)+ev->len;
            }
        }
        return result;
    }
};
struct NativeSeal {
    Pending pending;
    std::vector<FileEffect> effects;
    std::vector<Path> ordinary;
    TraceSummary trace;
};
enum class NativeCase { Changes,OutputsOnly,Failed,UnknownType,Dependencies,UnselectedOverwrite };
class NativeStage {
    friend class Engine;
    View view_;
    std::map<Path,Fd> pins_;
    std::map<Path,Stamp> ordinary_;
    std::pair<dev_t,ino_t> root_identity_;
    FixtureTrace trace_;
    pid_t child_=-1;
    Fd ack_;
    bool complete_{},success_{},sealed_{},expects_descendant_{},complete_known_base_{};
    static void fixed_child(const Root& root,NativeCase mode) {
        if(mode==NativeCase::UnselectedOverwrite){
            write_new(root,"node_modules/pkg/untouched.bin","unselected collision");return;
        }
        if(mode==NativeCase::Dependencies) {
            overwrite(root,".venv/lib/pkg.bin","updated Python dependency by task");
            write_new(root,"results/calc.bin","ordinary calculation output");
            write_new(root,"node_modules/pkg/generated.bin","ordinary new dependency-side artifact");
            auto descendant=::fork();if(descendant<0)sysfail("dependency fixture descendant");
            if(descendant==0){
                try{overwrite(root,"node_modules/pkg/index.bin","updated Node dependency by descendant");::_exit(0);}
                catch(...){::_exit(82);}
            }
            int status{};while(::waitpid(descendant,&status,0)<0){if(errno!=EINTR)sysfail("wait dependency descendant");}
            require(WIFEXITED(status)&&WEXITSTATUS(status)==0,"dependency fixture descendant failure");
            return;
        }
        if(mode==NativeCase::OutputsOnly) {
            write_new(root,"only-output.txt","ordinary-only");
            write_new(root,"temporary.txt","discard");root.erase("temporary.txt");return;
        }
        if(mode==NativeCase::UnknownType) {
            root.fixture_symlink("foreign-type","input.txt");return;
        }
        overwrite(root,"input.txt","changed previous input");
        if(mode==NativeCase::Failed)throw std::runtime_error("fixed nonzero child after modification");
        root.erase("delete.txt");
        root.rename_file("source.txt","renamed.txt");
        root.rename_file("overwrite-from.txt","overwrite-to.txt");
        // Identical contents under a new inode do not prove a rename.
        write_new(root,"same-bytes.bin",read_text(root,"copy-source.txt"));
        root.erase("copy-source.txt");
        write_new(root,"generated.bin","new calculation result");
        write_new(root,"temporary.txt","transient");root.erase("temporary.txt");
        // Real mmap write in the staged copy; file watches may not report
        // it, so protected byte comparison is the correctness boundary.
        {
            auto fd=root.open("mapped.bin",true);require(fd.has_value(),"mmap input missing");
            auto length=metadata(*fd).size;require(length>0&&length<=4096,"mmap fixture length");
            void* p=::mmap(nullptr,length,PROT_READ|PROT_WRITE,MAP_SHARED,fd->get(),0);
            if(p==MAP_FAILED)sysfail("fixture mmap");
            static_cast<char*>(p)[0]='X';
            int synced=::msync(p,length,MS_SYNC);int unmapped=::munmap(p,length);
            checked(synced,"fixture mmap sync");checked(unmapped,"fixture munmap");
            checked(::fsync(fd->get()),"fixture mmap file flush");
        }
        auto descendant=::fork();if(descendant<0)sysfail("fixture descendant");
        if(descendant==0) {
            try{overwrite(root,"descendant.txt","changed by known descendant");::_exit(0);}
            catch(...){::_exit(80);}
        }
        int status{};while(::waitpid(descendant,&status,0)<0){if(errno!=EINTR)sysfail("wait fixture descendant");}
        require(WIFEXITED(status)&&WEXITSTATUS(status)==0,"fixture descendant failed");
    }
    NativeStage(View&& view,std::map<Path,Fd>&& pins,bool complete_known_base,bool nested)
        :view_(std::move(view)),pins_(std::move(pins)),root_identity_(view_.upper_.identity()),
         trace_(view_.upper_,nested),complete_known_base_(complete_known_base) {}
public:
    NativeStage(const NativeStage&)=delete;NativeStage& operator=(const NativeStage&)=delete;
    ~NativeStage(){
        // All fixed child paths terminate; own known child only, no global
        // process scanning or arbitrary pid termination.
        if(child_>0&&!complete_){int status;while(::waitpid(child_,&status,0)<0&&errno==EINTR){}}
    }
    std::vector<Path> fixture_staged_paths()const{return view_.upper_.fixture_regular_files();}
    std::string fixture_read(const Path& path)const{return read_text(view_.upper_,path);}
    void fixture_disable_hints(){require(child_<0,"already started");trace_.fixture_disable();}
    void start(NativeCase mode) {
        require(child_<0&&!complete_&&!sealed_,"fixture process already started");
        expects_descendant_=mode==NativeCase::Changes||mode==NativeCase::Dependencies;
        int pipe[2]{};checked(::pipe2(pipe,O_CLOEXEC),"fixture terminal pipe");
        Fd read(pipe[0]),write(pipe[1]);
        child_=::fork();if(child_<0)sysfail("fixture child");
        if(child_==0) {
            read=Fd();
            try {
                fixed_child(view_.upper_,mode);
                char marker=expects_descendant_?'D':'N'; // sent only after known descendant wait
                write_all(write,&marker,1);::_exit(0);
            }catch(...){::_exit(81);}
        }
        ack_=std::move(read);
    }
    bool wait() {
        require(child_>0&&!complete_,"fixture child wait state");
        int status{};while(::waitpid(child_,&status,0)<0){if(errno!=EINTR)sysfail("fixture wait");}
        complete_=true;char marker=0;ssize_t n;
        do{n=::read(ack_.get(),&marker,1);}while(n<0&&errno==EINTR);
        ack_=Fd();success_=WIFEXITED(status)&&WEXITSTATUS(status)==0&&n==1
                &&marker==(expects_descendant_?'D':'N');
        return success_;
    }
};
