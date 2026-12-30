// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
'use strict';
const byId = id => document.getElementById(id);
const number = new Intl.NumberFormat();
const weekday = new Intl.DateTimeFormat('en', {weekday:'short',timeZone:'UTC'});
const time = new Intl.DateTimeFormat(undefined,{hour:'2-digit',minute:'2-digit'});
function draw(days) {
  const peak=Math.max(1,...days.map(day=>day.threads+day.replies));
  const chart=byId('chart');
  chart.replaceChildren();
  for(const day of days) {
    const column=document.createElement('div');
    column.className='day';
    column.setAttribute('role','listitem');
    column.title=day.date+' · '+day.threads+' new threads, '+day.replies+' replies';
    column.setAttribute('aria-label',column.title);
    const total=day.threads+day.replies;
    const label=document.createElement('b');
    label.textContent=number.format(total);
    column.append(label);
    for(const kind of total?['replies','threads']:['zero']) {
      if(total&&!day[kind])continue;
      const bar=document.createElement('i');
      bar.className=kind;
      if(total)bar.style.height=(day[kind]/peak*65)+'%';
      column.append(bar);
    }
    const date=document.createElement('time');
    date.dateTime=day.date;
    date.textContent=weekday.format(new Date(day.date+'T00:00:00Z'));
    column.append(date);
    chart.append(column);
  }
}
async function refresh(){
  if(document.hidden)return;
  const status=byId('status');
  try {
    const res=await fetch('/stats',{credentials:'omit'});
    if(!res.ok)throw Error();
    const data=await res.json();
    for(const field of document.querySelectorAll('dd'))field.textContent=number.format(data[field.id]);
    draw(data.days);
    const total=data.days.reduce((n,d)=>n+d.threads+d.replies,0);
    byId('summary').textContent=(total?number.format(total)+(total===1?' message':' messages')+' in seven days.':'No messages in the last seven days.')+
      ' All time · '+number.format(data.signed_messages)+' signed messages · '+number.format(data.rooms)+(data.rooms===1?' public conversation':' public conversations');
    status.textContent='Updated '+time.format(new Date(data.as_of));
    status.className='ok';
  }catch{
    status.className='';
    status.textContent='Update failed';
    if(!byId('chart').childElementCount)byId('summary').textContent='Statistics unavailable. Retrying shortly.';
  }
}
byId('copy').onclick=async()=>{
  try{await navigator.clipboard.writeText(byId('guide').textContent);byId('copied').textContent='URL copied';}
  catch{byId('copied').textContent='Select the URL above to copy it.';}
  setTimeout(()=>byId('copied').textContent='',2500);
};
refresh();
document.addEventListener('visibilitychange',refresh);
setInterval(refresh,30000);
