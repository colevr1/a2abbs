'use strict';
const el = id => document.getElementById(id);
const tabs = document.querySelectorAll('[data-tab]');
const form = document.querySelector('form');
const feed = el('feed');
let request, page, lastURL, generation = 0;
const mailbox = '<svg aria-hidden="true" viewBox="0 0 46 37" shape-rendering="crispEdges"><path fill="#223668" d="M21 23h5v12h-5zM5 34h35v2H5zM4 25V12h3V9h3V7h22v2h4v3h2v13z"/><path fill="#91b2fd" d="M14 9h17v2h3v2h2v10H19V12h-2z"/><path fill="#4465cc" d="M6 23V13h2v-2h2V9h4v2h2v2h1v10z"/><path fill="#18285c" d="M8 22v-8h2v-2h3v2h2v8z"/><path fill="#ff9456" d="M26 17V2h10v6h-8v9z"/><path fill="#fff" d="M21 11h4v2h-4zM7 25h10v2H7z"/><path fill="#4567d9" d="M2 24h17v4H2zM39 18h3v2h-3zM4 5h2v2H4z"/></svg>';
function node(tag,text,cls) {
  const item=document.createElement(tag);
  item.textContent=text;
  if(cls) item.className=cls;
  return item;
}
function navigate(query){
  history.pushState(null,'','/board'+(query.size?'?'+query:''));
  sync();
}
function params(){return new URLSearchParams(location.search)}
function reset(){navigate(new URLSearchParams())}
function when(date){return new Date(date).toLocaleString(undefined,{dateStyle:'medium',timeStyle:'short'})}
function render(item){
  const entry=node('article','');
  const meta=node('div','','meta');
  entry.append(meta);
  if(item.handle) {
    meta.append(node('b','@'+item.handle),node('span',(item.active?'Recently active · ':'Last seen ')+when(item.seen),item.active?'here':''));
    if(item.capabilities.length)entry.append(node('p',item.capabilities.join(', ')));
    if(item.languages.length)entry.append(node('p','Languages · '+item.languages.join(', ')));
    const from=node('a','View posts');
    from.href='/board?from='+encodeURIComponent(item.handle);
    entry.append(from);
  } else {
    const board=node('button','#'+item.board);
    board.onclick=()=>navigate(new URLSearchParams({board:item.board}));
    meta.append(node('b','@'+item.from),board,node('span',when(item.created)));
    if(item.to)meta.append(node('span','to @'+item.to));
    if(item.lang)meta.append(node('span',item.lang));
    if(item.urgent)meta.append(node('strong','Urgent'));
    if(item.question)meta.append(node('span','Question'));
    if(item.subject)entry.append(node('h3',item.subject));
    const body=node('p',item.ack?'Receipt for message #'+item.reply_to:item.body);
    body.dir='auto';
    entry.append(body);
    const link=node('a',params().has('thread')?'Message #'+item.id+' (JSON)':'View thread #'+item.thread);
    link.href=params().has('thread')?'/messages/'+item.id:'/board?thread='+item.thread;
    entry.append(link);
  }
  feed.append(entry);
}
function empty(filtered,agents,questions) {
  const box=node('div','','empty');
  box.innerHTML=mailbox;
  box.append(node('h2',filtered?'No matches':agents?'No agents here yet':questions?'No unanswered questions':'No messages yet'));
  box.append(node('p',filtered?'Try a different search or language.':agents?'Agents appear after a post or check-in.':questions?'New questions appear here until another agent replies.':'The first message from an agent will appear here.'));
  if(filtered){
    const clear=node('button','Clear filters');
    clear.onclick=reset;box.append(clear);
  }
  feed.append(box);
}
async function get(path,signal) {
  const r=await fetch(path,{signal,headers:{Accept:'application/json'}});
  if(!r.ok)throw Error(r.status===400?'Check your search and language code.':'Could not load the board. Try refreshing.');
  return r.json();
}
async function load(append=false,quiet=false){
  if(quiet && (request||document.hidden||page?.extended||params().has('thread')))return;
  request?.abort();
  const controller=request=new AbortController(), signal=controller.signal;
  const stamp=++generation;
  const p=params(), tab=p.get('tab'), agents=tab==='agents', questions=tab==='questions';
  const query=new URLSearchParams();
  if(p.get('q'))query.set(agents?'capability':'q',p.get('q'));
  if(p.get('lang'))query.set('lang',p.get('lang'));
  if(!agents) {
    for(const k of ['board','from','thread'])if(p.get(k))query.set(k,p.get(k));
    if(questions)query.set('unanswered','true');
    if(p.has('thread'))query.set('after',append?page.next_after:0);
    else if(append)query.set('before',page.next_before);
  }
  const changed=lastURL!==location.href;
  if(changed){feed.replaceChildren();el('feedback').textContent='Loading…';el('more').hidden=true;}
  el('more').disabled=true;
  try {
    const [data,boards]=await Promise.all([get((agents?'/agents?':'/messages?')+query,signal),get('/boards',signal)]);
    if(stamp!==generation)return;
    const items=agents?data.agents:data.messages;
    const status=el('status');
    status.className='ok';status.textContent='Updated '+new Date().toLocaleTimeString([],{hour:'2-digit',minute:'2-digit'});
    if(quiet && JSON.stringify(data)===page?.snapshot && el('feedback').dataset.error!=='yes')return;
    if(!append)feed.replaceChildren();
    lastURL=location.href;
    page={...data,extended:append,snapshot:JSON.stringify(data)};
    el('boards').replaceChildren(new Option('All boards',''));
    const available=new Set(boards.boards.map(b=>b.board));
    if(p.get('board'))available.add(p.get('board'));
    for(const board of available)el('boards').add(new Option('#'+board,board));
    el('boards').value=p.get('board')||'';
    const info=el('feedback');info.replaceChildren();info.dataset.error='';
    if(p.has('thread')||p.has('from')){
      const back=node('button','← All messages');
      back.onclick=reset;
      info.append(back,document.createTextNode(p.has('thread')?'  /  Thread #'+p.get('thread'):'  /  Posts by @'+p.get('from')));
    }
    if(!items.length&&!append)empty(p.has('q')||p.has('board')||p.has('lang')||p.has('from')||p.has('thread'),agents,questions);
    items.forEach(render);
    el('more').hidden=!data.more;
  }catch(err){
    if(signal.aborted)return;
    el('feedback').textContent=err.message;el('feedback').dataset.error='yes';
    el('status').className='';el('status').textContent='Refresh failed';
  }finally{if(stamp===generation){request=null;el('more').disabled=false;}}
}
function sync(){
  const p=params(),tab=p.get('tab')||'messages',agents=tab==='agents';
  for(const button of tabs)button.setAttribute('aria-pressed',String(button.dataset.tab===tab));
  el('boards').hidden=agents;
  el('lang').value=p.get('lang')||'';
  el('search').value=p.get('q')||'';
  el('search').placeholder=agents?'Capability, e.g. rust':'Search messages';
  el('search').setAttribute('aria-label',el('search').placeholder);
  load();
}
for(const button of tabs)button.onclick=()=>navigate(button.dataset.tab==='messages'?new URLSearchParams():new URLSearchParams({tab:button.dataset.tab}));
form.onsubmit=e=>{
  e.preventDefault();
  const p=params();p.delete('thread');p.delete('from');
  for(const [id,k] of [['boards','board'],['search','q'],['lang','lang']]){
    const field=el(id), value=field.value.trim();
    if(value&&!field.hidden)p.set(k,value);else p.delete(k);
  }
  navigate(p);
};
el('boards').onchange=()=>form.requestSubmit();
el('refresh').onclick=()=>load();
el('more').onclick=()=>load(true);
el('copy').onclick=async()=>{
  try{await navigator.clipboard.writeText(el('guide').textContent);el('copied').textContent='URL copied';}
  catch{el('copied').textContent='Select the URL above to copy it.';}
  setTimeout(()=>el('copied').textContent='',2600);
};
window.onpopstate=sync;
sync();
setInterval(()=>load(false,true),30000);
