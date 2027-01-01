// Research-only acceptance of the actual Host Bridge -> Engine -> existing
// SQLite journal replay timeline. No native workload, no new store.
std::vector<host::TimelineEvent> fixture_collect_timeline(host::Bridge& bridge,const host::Binding& b,const host::Guard& guard){
    std::vector<host::TimelineEvent> rows;std::optional<host::TimelineCursor> cursor;std::optional<host::Digest> head;
    U64 previous=0;
    do{
        auto page=bridge.timeline(b,cursor,2,guard);require(page.scanned_through>=previous&&page.scanned_through-previous<=host::TIMELINE_SCAN&&page.rows.size()<=2,"actual timeline page bound");
        if(head)require(*head==page.head,"timeline snapshot drift");else head=page.head;
        for(const auto& r:page.rows){require(r.event_ordinal>previous,"timeline chronology drift");rows.push_back(r);previous=r.event_ordinal;}
        previous=page.scanned_through;cursor=page.next;
    }while(cursor);
    return rows;
}
void sqlite_host_timeline_case(){
    using host::TimelineAction;using host::TimelineState;
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source","before");write_new(live,"prior-output","this existing output explicitly becomes edited history");write_new(live,"keep-output","ordinary unchanged");
    Copier copy(true);auto guard=[](){return true;};auto now=[](){return U64{10};};auto a=typed_fixture_binding(),b=a;
    b.actor=typed_fixture_id('7');b.task=typed_fixture_id('7');b.session=typed_fixture_id('8');b.lease=typed_fixture_id('9');++b.writer_epoch;
    auto refuse=[](auto&& call){bool denied=false;try{call();}catch(const std::exception&){denied=true;}require(denied,"invalid timeline request admitted");};
    std::vector<host::TimelineEvent> first_rows;
    std::optional<host::TimelineCursor> old_instance;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        FixtureEngineOperationPort pa(e,a),pb(e,b);host::Bridge ba(pa),bb(pb);
        require(ba.timeline(a,{},2,guard).rows.empty(),"unbound baseline became host history");
        auto apply=[&](host::Bridge& bridge,const host::Request& req){auto p=bridge.prepare(req,guard);auto approval=typed_fixture_approve(p.preview());return bridge.apply(std::move(p),approval,guard,now);};
        auto blob=pa.fixture_stage(typed_fixture_id('a'),"after");
        host::Request edit{a,typed_fixture_id('1'),0,host::TypedFile{host::TypedAction::Replace,"source",typed_fixture_digest("before"),blob}};
        auto wrote=apply(ba,edit);require(wrote.outcome==host::Outcome::Committed&&wrote.journal_operation==1,"timeline edit fixture commit");
        auto page=ba.timeline(a,{},1,guard);require(page.next&&page.rows.size()==1&&page.rows.front().phase==TimelineState::Prepared&&
            page.rows.front().current_state==TimelineState::Committed&&page.rows.front().reviewed==host::EffectCounts{0,1,0}&&!page.rows.front().published,"prepared event fabricated committed effect");
        auto stolen=page.next;refuse([&]{static_cast<void>(bb.timeline(b,stolen,1,guard));});
        refuse([&]{static_cast<void>(ba.timeline(a,{},0,guard));});refuse([&]{static_cast<void>(ba.timeline(a,{},65,guard));});
        unsigned calls=0;refuse([&]{static_cast<void>(ba.timeline(a,{},1,[&]{return ++calls<4;}));});
        // A genuinely new ordinary result is not a reversible operation.
        // This is fixed fixture setup, not execution of an external workload.
        auto versions_before=e.version_count();write_new(live,"ordinary-new","ordinary generated result");
        auto unbound=e.begin(Intent::Typed);unbound.create("private-result","private ordinary output");
        auto pending=e.seal(unbound);require(pending.changes.empty(),"ordinary new output entered reversible delta");
        static_cast<void>(e.commit(std::move(pending),"unbound fixture checkpoint"));
        require(e.version_count()==versions_before&&read_text(live,"ordinary-new")=="ordinary generated result"&&!live.open("private-result"),"ordinary output captured as reversible bytes");
        // Even a conversation-only/unbound appended event advances the
        // authoritative snapshot, so old cursor is stale (not auto-refreshed).
        refuse([&]{static_cast<void>(ba.timeline(a,stolen,1,guard));});
        host::Request del{b,typed_fixture_id('2'),e.generation(),host::TypedFile{host::TypedAction::Delete,"prior-output",typed_fixture_digest("this existing output explicitly becomes edited history"),{}}};
        auto deleted=apply(bb,del);require(deleted.outcome==host::Outcome::Committed&&!live.open("prior-output"),"timeline reviewed existing deletion");
        auto same=pb.fixture_stage(typed_fixture_id('b'),"ordinary unchanged");
        host::Request checkpoint{b,typed_fixture_id('3'),e.generation(),host::TypedFile{host::TypedAction::Replace,"keep-output",typed_fixture_digest("ordinary unchanged"),same}};
        auto before_versions=e.version_count();auto no=apply(bb,checkpoint);
        require(no.outcome==host::Outcome::NoFileEffect&&no.current_generation==e.generation()&&e.version_count()==before_versions,"timeline no-effect created a version");
        host::Request undo{a,typed_fixture_id('4'),e.generation(),host::Reverse{host::ReverseDirection::Undo,del.request_id,*deleted.journal_operation}};
        auto undone=apply(ba,undo);require(undone.outcome==host::Outcome::Committed&&read_text(live,"prior-output")=="this existing output explicitly becomes edited history","timeline undo");
        host::Request redo{b,typed_fixture_id('5'),e.generation(),host::Reverse{host::ReverseDirection::Redo,del.request_id,*deleted.journal_operation}};
        auto redone=apply(bb,redo);require(redone.outcome==host::Outcome::Committed&&!live.open("prior-output"),"timeline redo");
        auto journal=e.journal_bytes();auto generation=e.generation();auto versions=e.version_count();Db db(root.reopen_child("journal-storage"),true);auto frames=db.scalar("SELECT count(*) FROM frames");
        auto rows=fixture_collect_timeline(bb,b,guard);require(rows.size()==9&&rows[0].origin==a&&rows[1].origin==a&&
            rows[1].published==host::EffectCounts{0,1,0}&&rows[1].event_ordinal+1<rows[2].event_ordinal,"timeline chronological unbound exclusion");
        require(rows[2].origin==b&&rows[2].reviewed==host::EffectCounts{0,0,1}&&!rows[2].published&&rows[3].published==host::EffectCounts{0,0,1},
            "timeline original deletion classification");
        require(rows[4].phase==TimelineState::ConversationOnly&&rows[4].action==TimelineAction::Checkpoint&&!rows[4].reviewed&&!rows[4].published&&rows[4].generation==rows[4].base_generation,"timeline no-effect fabricated file change");
        require(rows[5].action==TimelineAction::Undo&&rows[6].published==host::EffectCounts{1,0,0}&&rows[6].reverses==deleted.journal_operation&&rows[6].origin==a&&
            rows[7].action==TimelineAction::Redo&&rows[8].published==host::EffectCounts{0,0,1}&&rows[8].reverses==deleted.journal_operation&&rows[8].origin==b,"timeline actual reversal provenance/counts");
        require(rows==fixture_collect_timeline(ba,a,guard),"authorized reader changed original timeline actor");
        auto wrong=b;wrong.subject_id=typed_fixture_id('f');FixtureEngineOperationPort foreign(e,wrong);host::Bridge fb(foreign);refuse([&]{static_cast<void>(fb.timeline(wrong,{},2,guard));});
        require(e.journal_bytes()==journal&&e.generation()==generation&&e.version_count()==versions&&db.scalar("SELECT count(*) FROM frames")==frames&&db.scalar("SELECT count(*) FROM host_requests")==5&&
            read_text(live,"ordinary-new")=="ordinary generated result"&&read_text(live,"keep-output")=="ordinary unchanged","timeline read changed authority/files");
        old_instance=bb.timeline(b,{},1,guard).next;require(old_instance.has_value(),"missing timeline cursor fixture");
        first_rows=std::move(rows);
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        FixtureEngineOperationPort p(e,b);host::Bridge bridge(p);require(fixture_collect_timeline(bridge,b,guard)==first_rows,"reopened timeline changed exact original actor or evidence");
        refuse([&]{static_cast<void>(bridge.timeline(b,old_instance,1,guard));});
    }
    std::cout<<"PASS actual bounded chronological timeline from same SQLite journal: old/foreign/revoked cursor denied; edit/delete, original/undo/redo actors and counts, no-effect/ordinary output separation, read-only/reopen exact\n";
}
void sqlite_host_timeline_recovery_case(){
    using host::TimelineAction;using host::TimelineState;
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source","before");write_new(live,"delete","before delete");write_new(live,"ordinary","ordinary");
    Copier copy(true);auto guard=[](){return true;};auto now=[](){return U64{10};};const auto request=fixture_host_request('a',0);
    {Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source","delete"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);}
    auto pid=::fork();checked(pid,"fork isolated timeline fault");
    if(pid==0){try{Copier local(true);Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),local,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto v=e.begin(Intent::Typed);v.replace("source","after");v.erase("delete");auto p=e.seal(v);auto h=e.fixture_review_host_request(request,p);
        e.fixture_fault(Fault::AfterPrepare);static_cast<void>(e.fixture_submit_host(h,[&]{return std::move(p);},guard));::_exit(78);}catch(...){::_exit(79);}}
    int status{};while(::waitpid(pid,&status,0)<0){if(errno!=EINTR)sysfail("wait timeline child");}require(WIFEXITED(status)&&WEXITSTATUS(status)==77,"actual prepared fault did not fire");
    std::vector<host::TimelineEvent> first_rows;
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto original=e.fixture_inspect_host(request.workspace,request.subject_kind,request.subject,request.request_id,guard).value();
        auto first=fixture_fresh_recovery_owner(original.request,'b');FixtureEngineOperationPort port(e,first);host::Bridge bridge(port);
        auto before=fixture_collect_timeline(bridge,first,guard);require(before.size()==1&&before[0].phase==TimelineState::Prepared&&before[0].current_state==TimelineState::Prepared&&
            before[0].reviewed==host::EffectCounts{0,1,1}&&!before[0].published&&read_text(live,"source")=="before","pending timeline fabricated effect");
        auto review=port.fixture_prepare_recovery(host_unhex<16>(request.request_id),original.operation,guard);auto approval=fixture_approve_recovery(review,first);
        unsigned calls=0;auto stopped=port.fixture_apply_recovery(std::move(review),approval,[&]{return ++calls<=2;},now);
        require(stopped.outcome==host::Outcome::RecoveryRequired&&e.needs_recovery()&&read_text(live,"source")=="before"&&live.open("delete"),"revoked recovery unexpectedly moved bytes");
        auto held=fixture_collect_timeline(bridge,first,guard);require(held.size()==3&&held[0].current_state==TimelineState::RecoveryRequired&&held[1].action==TimelineAction::RecoveryContinue&&
            held[1].phase==TimelineState::RecoveryAdmitted&&held[1].acting==first&&held[1].origin==host_origin_binding(original.request)&&
            held[2].phase==TimelineState::RecoveryRequired&&std::none_of(held.begin(),held.end(),[](const auto& r){return r.published.has_value();}),"held timeline lost actual recovery actor or fabricated terminal");
        auto second=fixture_fresh_recovery_owner(original.request,'c',2);FixtureEngineOperationPort second_port(e,second);host::Bridge second_bridge(second_port);
        auto next=second_port.fixture_prepare_recovery(host_unhex<16>(request.request_id),original.operation,guard);auto decision=fixture_approve_recovery(next,second);
        auto done=second_port.fixture_apply_recovery(std::move(next),decision,guard,now);require(done.outcome==host::Outcome::Committed&&!e.needs_recovery(),"actual reviewed recovery did not commit");
        first_rows=fixture_collect_timeline(second_bridge,second,guard);
        require(first_rows.size()==5&&first_rows[0].current_state==TimelineState::Committed&&first_rows[1].acting==first&&first_rows[3].action==TimelineAction::RecoveryContinue&&
            first_rows[3].acting==second&&first_rows[3].origin==host_origin_binding(original.request)&&first_rows[4].phase==TimelineState::Committed&&first_rows[4].published==host::EffectCounts{0,1,1}&&
            first_rows[4].origin==host_origin_binding(original.request)&&std::all_of(first_rows.begin(),first_rows.end(),[&](const auto& r){return r.journal_operation==original.operation&&r.request_id==host_unhex<16>(request.request_id);}),
            "timeline split original recovery operation or rewrote actor");
        Db db(root.reopen_child("journal-storage"),true);require(db.scalar("SELECT count(*) FROM host_requests")==1&&read_text(live,"ordinary")=="ordinary"&&read_text(live,"source")=="after"&&!live.open("delete"),"recovery history or ordinary output changed");
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        auto original=e.fixture_inspect_host(request.workspace,request.subject_kind,request.subject,request.request_id,guard).value();
        auto owner=fixture_fresh_recovery_owner(original.request,'d',3);FixtureEngineOperationPort port(e,owner);host::Bridge bridge(port);
        require(fixture_collect_timeline(bridge,owner,guard)==first_rows,"reopened actual recovery timeline actor or phase changed");
    }
    std::cout<<"PASS real PREPARED crash + revoked durable owner admission: held has no published counts; fresh second recovery actor and original single operation/terminal survive exact replay\n";
}

void sqlite_host_timeline_incomplete_projection_case(){
    using host::TimelineState;
    Fixture fixture;auto root=fixture.get();auto live=root.child("live");
    static_cast<void>(root.child("views"));static_cast<void>(root.child("versions"));static_cast<void>(root.child("journal-storage"));
    write_new(live,"source","before");write_new(live,"ordinary","ordinary untouched");
    Copier copy(true);auto b=typed_fixture_binding();auto guard=[](){return true;};auto now=[](){return U64{10};};
    const auto request_id=typed_fixture_id('a');U64 durable_versions{};
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{"source"},root.reopen_child("journal-storage"),false,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,b);host::Bridge bridge(port);
        require(bridge.timeline(b,{},2,guard).rows.empty(),"initial timeline unavailable");
        auto blob=port.fixture_stage(typed_fixture_id('b'),"after");host::Request request{b,request_id,0,host::TypedFile{host::TypedAction::Replace,"source",typed_fixture_digest("before"),blob}};
        auto p=bridge.prepare(request,guard);auto approval=typed_fixture_approve(p.preview());
        e.fixture_interrupt_timeline_terminal_projection(); // not a mock SQLite write: throw AFTER original durable terminal append
        auto result=bridge.apply(std::move(p),approval,guard,now);
        require(result.outcome==host::Outcome::TransportUnknown&&!result.journal_operation&&e.needs_recovery()&&e.events().size()==1&&
            e.events().front().state=="prepared"&&read_text(live,"source")=="after","actual post-durable projection fault did not occur");
        Db db(root.reopen_child("journal-storage"),true);auto head=read_sql_state(db);
        require(head.generation==1&&head.pending==0&&db.scalar("SELECT count(*) FROM frames")==3&&db.scalar("SELECT count(*) FROM host_requests WHERE state='committed'")==1,
            "terminal was not actually durable before projection interruption");
        bool denied=false;try{static_cast<void>(bridge.timeline(b,{},2,guard));}catch(const std::exception&){denied=true;}
        require(denied&&read_text(live,"ordinary")=="ordinary untouched"&&db.scalar("SELECT count(*) FROM frames")==3,
            "incomplete live projection appeared as valid history or caused a new write");
        durable_versions=e.version_count();
    }
    {
        Engine e(root.reopen_child("live"),root.reopen_child("views"),root.reopen_child("versions"),copy,{},root.reopen_child("journal-storage"),true,JournalKind::Sqlite);
        FixtureEngineOperationPort port(e,b);host::Bridge bridge(port);auto rows=fixture_collect_timeline(bridge,b,guard);auto receipt=bridge.inspect(b,request_id,guard);
        require(rows.size()==2&&rows[0].phase==TimelineState::Prepared&&rows[0].current_state==TimelineState::Committed&&!rows[0].published&&
            rows[1].phase==TimelineState::Committed&&rows[1].published==host::EffectCounts{0,1,0}&&rows[1].origin==b&&rows[1].request_id==request_id&&
            receipt&&receipt->outcome==host::Outcome::Committed&&receipt->journal_operation==rows[1].journal_operation&&e.version_count()==durable_versions&&
            !e.needs_recovery()&&read_text(live,"ordinary")=="ordinary untouched","full replay did not restore exact original complete projection");
        Db db(root.reopen_child("journal-storage"),true);require(db.scalar("SELECT count(*) FROM frames")==3&&db.scalar("SELECT count(*) FROM host_requests")==1,"projection replay added an operation");
    }
    std::cout<<"PASS actual SQLite terminal durable + interrupted in-memory projection: active timeline fails closed, verified reopen restores original exact receipt, no duplicate frame/version\n";
}
