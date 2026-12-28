interface ItemSummary { title: string; id: string; }
async function startup(data: {id:string}, reason:number):Promise<{plugin:string, matches:ItemSummary[]}> {
    const matches = await Zotero.Items.search("");
    return {plugin:data.id, matches:matches.map(item=>({title:item.getField("title"),id:item.id}))};
}
async function shutdown(_data:{id:string}, _reason:number):Promise<void> {}
