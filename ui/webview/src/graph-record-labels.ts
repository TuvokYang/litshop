export function graphRevisionLabel(pin:{projectGeneration:string;graphRevision:string}|undefined,actual:string|undefined,generation:string){
 const out:string[]=[];if(pin)out.push((pin.projectGeneration===generation?'固定':'旧代固定')+' v'+pin.graphRevision);if(actual)out.push('实际 v'+actual);return out.join(' / ');
}
