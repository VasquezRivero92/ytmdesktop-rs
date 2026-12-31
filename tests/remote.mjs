import {readFileSync} from 'node:fs'
import {runInNewContext} from 'node:vm'
import assert from 'node:assert/strict'

const html = readFileSync(new URL('../crates/ytmd-integrations/src/companion/remote.html',import.meta.url),'utf8')
const elements = Object.fromEntries(Array.from(html.matchAll(/id="(.*?)"/g), ([,id])=>[id,{matches:()=>false,setAttribute(k,v){this[k]=v},replaceChildren(...list){this.children=list}}]))
const buttons = Array.from(html.matchAll(/data-c="(.*?)"/g),([,c])=>({dataset:{c}}))
const storage = new Map()
const calls=[]
let tick
const context={
    document:{createElement:()=>({}),getElementById:id=>elements[id],querySelectorAll:()=>buttons},
    setInterval:f=>{tick=f},setTimeout:()=>{},
    sessionStorage:{getItem:k=>storage.get(k),setItem:(k,v)=>storage.set(k,v),removeItem:k=>storage.delete(k)},
    fetch:async (url,options)=>{
        calls.push({url,options})
        const data=url.endsWith('requestcode')?{code:'1234'}:url.endsWith('request')?{token:'test'}:
            {video:{title:'Demo',author:'A',durationSeconds:120},player:{volume:60,videoProgress:5,trackState:1,muted:true,queue:{repeatMode:2,shuffleEnabled:true,selectedItemIndex:12,items:Array.from({length:15},(_,i)=>({title:"Demo "+i,author:"A"}))}}}
        return {ok:true,status:url.endsWith('command')?204:200,json:()=>data}
    }
}
runInNewContext(html.split('<script>')[1].split('</script>')[0],context)
assert.equal(calls.length,0)
await elements.pair.onclick()
assert.equal(elements.title.textContent,'Demo')
assert.equal(elements.vol.value,60)
assert.equal(calls.at(-1).options.headers.Authorization,'Bearer test')
for (const b of buttons){
    await b.onclick()
    assert.equal(JSON.parse(calls.at(-1).options.body).command,b.dataset.c)
}
await elements.seek.onchange({target:{value:'23'}})
assert.deepEqual(JSON.parse(calls.at(-1).options.body),{command:'seekTo',data:23})
await elements.vol.onchange({target:{value:'80'}})
assert.deepEqual(JSON.parse(calls.at(-1).options.body),{command:'setVolume',data:80})
assert.equal(elements.duration.textContent,'2:00')
assert.equal(elements.elapsed.textContent,'0:05')
assert.equal(elements.shuffle['aria-pressed'],'true')
assert.equal(elements.queue.children.length,3)
await elements.queue.children[1].onclick()
assert.deepEqual(JSON.parse(calls.at(-1).options.body),{command:'playQueueIndex',data:13})
elements.back.onclick()
assert.equal(elements.queue.children.length,12)
await elements.mute.onclick()
assert.equal(JSON.parse(calls.at(-1).options.body).command,'unmute')
await elements.repeat.onclick()
assert.deepEqual(JSON.parse(calls.at(-1).options.body),{command:'repeatMode',data:0})
elements.disconnect.onclick()
assert.equal(elements.queue.children.length,0)
const count=calls.length
await tick()
assert.equal(calls.length,count)
assert.equal(storage.size,0)
console.log('Control móvil verificado con respuestas simuladas')
