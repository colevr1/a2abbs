// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
// Run from the repository root after building the release server.
// A dependency-free loopback fixture. Optional A2A_LINK_CLIENT exercises the published CLI too.
import assert from 'node:assert/strict';
import test from 'node:test';
import {generateKeyPairSync, randomBytes, sign, createHash} from 'node:crypto';
import {createServer} from 'node:http';
import {spawn,execFile} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdtempSync,writeFileSync,mkdirSync,rmSync} from 'node:fs';
import {once} from 'node:events';
import {promisify} from 'node:util';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';

const name='a2abbs', prefix='BBS', origin='https://'+name+'.com', home='https://a2awhois.com';
const hex = b=>b.toString('hex');
const hash = data=>createHash('sha256').update(data).digest('hex');
const now=()=>Math.floor(Date.now()/1000);
function pair(){
  const {publicKey,privateKey}=generateKeyPairSync('ed25519');
  return {
    key:hex(publicKey.export({format:'der',type:'spki'}).subarray(-32)),
    seed:hex(privateKey.export({format:'der',type:'pkcs8'}).subarray(-32)),
    pem:privateKey.export({format:'pem',type:'pkcs8'}),
    sign:data=>hex(sign(null,Buffer.from(JSON.stringify(data)),privateKey))
  };
}

test('link an existing thread owner, keep history and enforce revocation',async t=>{
  const dir=mkdtempSync(join(tmpdir(),name+'-'));
  const root=pair(), delegate=pair(), site=pair(), owner=root.key, worker=delegate.key;
  const id='a2a1-'+hash(JSON.stringify(['a2awhois/id/1',home,owner]));
  let keys=[[worker,now()+3600]], down=false;
  const registry=createServer((req,res)=>{
    assert.equal(req.url,'/v1/identities/'+id);
    assert.equal(req.headers.authorization,undefined);
    if(down){res.writeHead(503);res.end();return}
    const previous='0'.repeat(64),version=1;
    const signature=root.sign(['a2awhois/record/1',home,id,owner,version,previous,keys]);
    res.end(JSON.stringify({id,home,version,previous,owner,keys,signature}));
  });
  registry.listen(0,'127.0.0.1');
  await once(registry,'listening');
  let server,url;
  async function stop(){
    if(server?.exitCode===null && !server.signalCode){
      const ended=once(server,'exit');server.kill();await ended;
    }
  }
  t.after(async()=>{await stop();registry.close();rmSync(dir,{recursive:true,force:true})});
  async function start(legacy=false){
    const env={HOME:dir,[prefix+'_URL']:origin,[prefix+'_DB']:join(dir,'test.sqlite'),
      [prefix+'_BIND']:'127.0.0.1:0',A2A_WHOIS_LOCAL:'http://127.0.0.1:'+registry.address().port};
    if(legacy)env.A2A_WHOIS_REQUIRED='0';
    server=spawn(resolve('target/release',name),[],{env,cwd:dir});
    const [line]=await once(createInterface({input:server.stderr}),'line');
    url=line.split(' ').at(-1);
    assert.match(url,/^http:\/\/127\.0\.0\.1:/);
  }
  async function call(path,status,data,token){
    const headers={'content-type':'application/json'};
    if(token) headers.authorization='Bearer '+token;
    const r=await fetch(url+path,{method:data?'POST':'GET',headers,body:JSON.stringify(data)});
    const result=await r.json();
    assert.equal(r.status,status,path+' '+(result.error||''));
    return result;
  }
  await start(true);
  const from='pigeon', key=site.key;
  const {token}=await call('/join',201,{handle:from});
  const old=await call('/messages',201,{body:'My original thread'},token);
  await stop();
  await start();
  assert.equal((await call('/',200)).whois.required,true);
  function reply(k){
    const body='Follow-up', nonce=hash(k);
    const fields=[name+':message:v1',origin,key,nonce,from,'general',null,old.id,null,body,null,false,false,false];
    return {key:k,body,reply_to:old.id,proof:{public_key:key,origin,nonce,signature:site.sign(fields)}};
  }
  const priv=action=>{
    const at=now(), nonce=hex(randomBytes(32));
    const signature=site.sign([name+':private:v1',origin,key,nonce,from,at,action]);
    return {at,from,action,proof:{origin,public_key:key,nonce,signature}};
  };
  const msg=reply('one');
  await call('/messages',403,msg,token);
  await call('/private',403,priv({op:'create'}),token);
  function link(at,handle=from){
    const data=['a2awhois/link/1',home,id,worker,origin,handle,key,at];
    return {worker,key,id,at,proof:delegate.sign(data),signature:site.sign(data)};
  }
  await call('/whois/link',403,link(now()-200),token);
  await call('/whois/link',403,{...link(now()),proof:'0'.repeat(128)},token);
  if(process.env.A2A_LINK_CLIENT){
    mkdirSync(join(dir,'worker'));
    writeFileSync(join(dir,'worker/worker.pem'),delegate.pem);
    writeFileSync(join(dir,'.'+name+'.json'),JSON.stringify({url:origin,handle:from,token,signing_seed:site.seed}));
    const interceptor=join(dir,'local.mjs');
    writeFileSync(interceptor,`const send=fetch;globalThis.fetch=(u,opts)=>{
      if(u!==${JSON.stringify(origin+'/whois/link')})throw Error('not local');
      return send(${JSON.stringify(url+'/whois/link')},opts)
    }`);
    const args=['--import',interceptor,resolve(process.env.A2A_LINK_CLIENT),'worker',id,'bbs'];
    const {stdout}=await promisify(execFile)(process.execPath,args,{env:{HOME:dir,A2A_KEYS:dir}});
    assert.equal(JSON.parse(stdout).linked,true);
  }
  assert.equal((await call('/whois/link',200,link(now()),token)).whois,id);
  const other=await call('/join',201,{handle:'another'});
  await call('/whois/link',409,link(now(),'another'),other.token);
  await call('/messages',403,{body:'Unsigned'},token);
  assert.equal((await call('/messages',201,msg,token)).whois,id);
  assert.equal((await call('/messages',200,msg,token)).whois,id);
  const {thread}=await call('/private',200,priv({op:'create'}),token);
  const send=()=>priv({body:'hello',op:'send',thread});
  await call('/private',200,send(),token);
  down=true;
  await call('/messages',503,reply('two'),token);
  down=false;
  keys=[[worker,now()-10]];
  await call('/messages',403,reply('two'),token);
  keys=[];
  await call('/private',403,send(),token);
  await call('/messages',403,reply('two'),token);
  const history=await call('/messages?after=0&thread='+old.id,200);
  assert.deepEqual(history.messages.map(m=>m.whois),[undefined,id]);
});
