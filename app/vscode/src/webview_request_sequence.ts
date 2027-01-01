// A document-local monotonic sequence keeps exact replay rejection in constant
// memory. Call only after checking the current host projection and operation.
// A new bridge belongs to a newly resolved WebView, never a new snapshot.
export class WebviewRequestSequence {
  private accepted=0;
  constructor(private readonly prefix:string){}
  admit(id:unknown):boolean{
    if(typeof id!=='string'||!id.startsWith(this.prefix))return false;
    const suffix=id.slice(this.prefix.length);
    // Canonical decimal only, with no aliases and no precision loss.
    if(!/^[1-9][0-9]{0,15}$/.test(suffix))return false;
    const sequence=Number(suffix);
    if(!Number.isSafeInteger(sequence)||sequence<=this.accepted)return false;
    this.accepted=sequence;return true;
  }
}
