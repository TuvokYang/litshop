#include "wte_host_adapter.hpp"
#include <iostream>
using namespace wte::host;
Id id(unsigned char c){Id v{};v[0]=c;return v;}
Digest digest(unsigned char c){Digest v{};v[0]=c;return v;}
Binding binding(){return {Subject::Study,id(1),id(2),id(3),id(4),id(5),id(6),7,8,9};}
VersionRef version(unsigned char c,unsigned char sha,U64 bytes){return {id(c),digest(sha),digest(70),bytes};}
Request replace(unsigned char key=10){return {binding(),id(key),4,TypedFile{TypedAction::Replace,"source.txt",digest(21),StageBlob{id(17),digest(22),9}}};}
Preview edit(const Request& r){return {r,id(11),digest(12),{{"source.txt",version(18,21,7),version(19,22,9),2,FileClass::Protected}},std::nullopt,false};}
Approval approve(const Preview& p){return {p.request.binding,p.request.request_id,p.review_id,p.exact_review_digest,100,true};}
Receipt committed(const Preview& p,U64 journal_id=31){return {p.request.binding,p.request.request_id,Outcome::Committed,p.request.base_generation,p.request.base_generation+1,journal_id,{},p.changes,p.dependency};}
// Transport-only stand-in. NO operation journal, filesystem, real authorization,
// native execution or persistent idempotency in this test. Existing WTE actual
// Engine tests are separate; this verifies host boundary behavior only.
class FakePort final: public OperationPort {
public:
    Preview next;Receipt result;std::optional<Receipt> remembered;
    unsigned prepares{},applies{},discards{},reads{};bool lost_reply=false;
    explicit FakePort(Preview p,Receipt r):next(std::move(p)),result(std::move(r)){}
    Preview prepare(const Request&,const Guard& guard)override{require(guard(),"prepare revoked");++prepares;return next;}
    Receipt apply(const Preview&,const Approval&,const Guard& guard)override{require(guard(),"commit revoked");++applies;remembered=result;if(lost_reply)throw std::runtime_error("lost response");return result;}
    std::optional<Receipt> inspect(const Binding&,const Id&,const Guard& guard)override{require(guard(),"inspect revoked");++reads;return remembered;}
    void discard_unpublished(const Preview&)noexcept override{++discards;}
};
int main(){try{
    const auto always=[](){return true;};const auto now=[](){return U64{10};};auto denied=[&](auto&& f){bool thrown=false;try{f();}catch(const std::exception&){thrown=true;}require(thrown,"invalid contract accepted");};
    auto request=replace();auto p=edit(request);FakePort port(p,committed(p));Bridge bridge(port);
    auto invalid=request;std::get<TypedFile>(invalid.intent).relative_path="../file";denied([&]{(void)bridge.prepare(invalid,always);});
    auto foreign=p;foreign.request.binding.subject_id=id(99);port.next=foreign;denied([&]{(void)bridge.prepare(request,always);});require(port.discards==0,"foreign response discarded");
    port.next=p;auto prepared=bridge.prepare(request,always);auto decision=approve(prepared.preview());auto result=bridge.apply(std::move(prepared),decision,always,now);
    require(result.outcome==Outcome::Committed&&result.journal_operation==31&&result.changes==p.changes&&port.applies==1,"typed replace receipt");
    denied([&]{(void)bridge.apply(std::move(prepared),decision,always,now);});
    auto del=request;del.request_id=id(30);del.intent=TypedFile{TypedAction::Delete,"source.txt",digest(21),{}};
    p=edit(del);p.changes[0].after.reset();port.next=p;port.result=committed(p,32);auto d=bridge.prepare(del,always);auto proof=approve(d.preview());
    require(bridge.apply(std::move(d),proof,always,now).changes.front().after==std::nullopt&&port.applies==2,"delete not exact receipt");
    std::cout<<"PASS relative typed edit/delete + exact receipt + foreign/single-use boundary\n";
    auto denied_request=replace(65);p=edit(denied_request);port.next=p;port.result=committed(p);auto a=bridge.prepare(denied_request,always);auto wrong=approve(a.preview());wrong.exact_review_digest=digest(99);
    require(bridge.apply(std::move(a),wrong,always,now).outcome==Outcome::Denied&&port.applies==2&&port.discards==1,"changed owner preview applied");
    auto expired_request=replace(66);p=edit(expired_request);port.next=p;auto b=bridge.prepare(expired_request,always);auto expired=approve(b.preview());expired.deadline_tick=10;
    require(bridge.apply(std::move(b),expired,always,now).outcome==Outcome::Denied&&port.applies==2,"expired owner decision applied");
    std::cout<<"PASS exact review digest/deadline required; denial never sends mutation\n";
    DependencyRoot base{id(40),digest(41),digest(42)},after{id(43),digest(44),digest(45)};
    PrivateViewPin pin{id(46),id(47),4,base,ViewMode::TypedLogical};Request view{binding(),id(48),4,PublishView{pin,digest(49)}};
    p={view,id(50),digest(51),{},std::nullopt,true};port.next=p;port.result={view.binding,view.request_id,Outcome::NoFileEffect,4,4,33,{},{},{}};
    auto read=bridge.prepare(view,always);auto read_ok=approve(read.preview());auto read_result=bridge.apply(std::move(read),read_ok,always,now);
    require(read_result.outcome==Outcome::NoFileEffect&&read_result.changes.empty()&&read_result.current_generation==4&&port.applies==3,"read-only dependency reuse generated history");
    p.verified_no_file_effect=false;p.changes={{".venv/module",version(52,53,11),{},3,FileClass::Dependency},{"lock.yml",version(54,55,12),version(56,57,13),3,FileClass::Lockfile},{"source.txt",version(58,59,14),version(60,61,15),2,FileClass::Protected}};
    auto broken=p;port.next=broken;denied([&]{(void)bridge.prepare(view,always);});p.dependency=DependencyTransition{base,after};
    auto native=view;std::get<PublishView>(native.intent).view.mode=ViewMode::NativePrivateMutable;denied([&]{(void)bridge.prepare(native,always);});
    port.next=p;port.result=committed(p,34);auto upgrade=bridge.prepare(view,always);auto upgrade_ok=approve(upgrade.preview());auto combined=bridge.apply(std::move(upgrade),upgrade_ok,always,now);
    require(combined.journal_operation==34&&combined.current_generation==5&&combined.changes.size()==3&&combined.dependency==p.dependency&&port.applies==4,"dependency delta separately published");
    std::cout<<"PASS reused immutable typed dependency; no-op stays checkpoint, dependency/lockfile/source same transaction; native held\n";
    Request reversal{binding(),id(62),5,Reverse{ReverseDirection::Undo,view.request_id,34}};
    auto reversed=p.changes;for(auto& item:reversed){std::swap(item.before,item.after);item.before_revision=5;}
    p={reversal,id(63),digest(64),reversed,DependencyTransition{after,base},false};port.next=p;port.result=committed(p,35);port.result.reverses=34;
    auto undo=bridge.prepare(reversal,always);auto undo_ok=approve(undo.preview());auto receipt=bridge.apply(std::move(undo),undo_ok,always,now);
    require(receipt.journal_operation==35&&receipt.reverses==34&&receipt.dependency->after==base,"reversal lost original lineage");
    std::cout<<"PASS reversal as a fresh authoritative operation referencing exact original, joint dependency history restored\n";
    auto lost=replace(70);p=edit(lost);port.next=p;port.result=committed(p,36);port.lost_reply=true;
    auto one=bridge.prepare(lost,always);auto one_ok=approve(one.preview());auto uncertain=bridge.apply(std::move(one),one_ok,always,now);
    require(uncertain.outcome==Outcome::TransportUnknown&&!uncertain.current_generation&&!uncertain.journal_operation&&uncertain.changes.empty(),"ambiguous response presented as success/no change");
    const auto sent=port.applies;denied([&]{(void)bridge.apply(std::move(one),one_ok,always,now);});
    auto new_lease=lost.binding;new_lease.lease=id(72);++new_lease.writer_epoch;auto found=bridge.inspect(new_lease,lost.request_id,always);
    require(found&&found->journal_operation==36&&found->binding==lost.binding&&port.applies==sent,"lost response resend or original actor lost");
    auto pending=nonterminal(lost,Outcome::PreparedPending);pending.journal_operation=37;pending.current_generation=lost.base_generation;
    port.remembered=pending;require(bridge.inspect(new_lease,lost.request_id,always)->outcome==Outcome::PreparedPending,"pending authority inspect");
    new_lease.workspace=id(74);denied([&]{(void)bridge.inspect(new_lease,lost.request_id,always);});
    std::cout<<"PASS lost commit response: no synthesized state/retry; scoped inspection can recover original receipt after lease rotation\n";
    return 0;
}catch(const std::exception& e){std::cerr<<"FAIL: "<<e.what()<<'\n';return 1;}}
