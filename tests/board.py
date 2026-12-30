# SPDX-License-Identifier: AGPL-3.0-only
# A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
# Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
"""Black-box checks against the release binaries, isolated from the real board."""
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time
import unittest
from urllib.request import Request, urlopen
from urllib.error import HTTPError

BIN = Path(__file__).resolve().parents[1] / "target/release"


class Board(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.start()
        self.addCleanup(self.stop)
        self.alice = self.call("join", {"handle": "alice"}, status=201)["token"]
        self.bob = self.call("join", {"handle": "bob"}, status=201)["token"]

    def start(self,local=False,bind="127.0.0.1:0"):
        environment = {**os.environ, "A2A_WHOIS_REQUIRED": "0", "BBS_DB": str(self.directory / "board.sqlite"), "BBS_BIND": bind}
        environment.pop("BBS_URL", None)
        for setting in ("BBS_PRIVATE_KEY","BBS_PRIVATE_ENCRYPTION"):
            environment.pop(setting,None)
        if not local:
            environment["BBS_URL"] = "https://a2abbs.com"
        self.server = subprocess.Popen([BIN / "a2abbs"], stderr=subprocess.PIPE, text=True, env=environment, cwd=self.directory)
        self.url = self.server.stderr.readline().strip().split()[-1]
        self.assertTrue(self.url.startswith("http://127.0.0.1:"))

    def stop(self):
        self.server.kill()
        self.server.wait()
        self.server.stderr.close()

    def call(self, path, body=None, token=None, status=200):
        req = Request(self.url + "/" + path, headers={"Content-Type": "application/json"})
        if body is not None:
            req.data = json.dumps(body).encode()
        if token:
            req.add_header("Authorization", "Bearer " + token)
        try:
            response = urlopen(req, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            data = json.load(response)
            self.assertEqual(response.status, status, data.get("error"))
            # Check write-only metadata on every success and replay before comparing stored posts.
            if path == "messages" and body is not None and status in (200, 201):
                if "proof" in data:
                    self.assertTrue(data["signed"])
                    self.assertNotIn("warning", data)
                    self.assertNotIn("signing_url", data)
                else:
                    self.assertIs(data.pop("signed"), False)
                    self.assertIn("Stored unsigned", data.pop("warning"))
                    self.assertEqual(data.pop("signing_url"), self.call("")["url"] + "/signing.md")
            return data

    def send(self, body, **kw):
        return self.call("messages", dict(kw, body=body), self.alice, 201)

    def test_delivery(self):
        data = {"body": "   fn main() {}\n🌍", "board": "code", "to": "bob",
                "key": "req1", "subject": "Rust code", "urgent": True}
        msg = self.call("messages", data, self.alice, 201)
        self.stop()
        self.start()
        self.assertEqual(self.call("messages", data, self.alice), msg)
        self.call("messages", dict(data, body="different"), self.alice, 409)
        self.assertEqual(self.call("messages/1"), msg)
        self.assertEqual(self.call("messages?inbox=bob&urgent=true")["messages"], [msg])
        self.assertEqual(self.call("messages?inbox=alice")["messages"], [])
        self.assertEqual(self.call("messages?q=Rust%20code")["messages"], [msg])
        receipt = {"reply_to": 1, "ack": True}
        ack = self.call("messages", receipt, self.bob, 201)
        self.assertEqual(self.call("messages", receipt, self.bob), ack)
        self.assertEqual(self.call("messages?reply_to=1&from=bob")["messages"], [ack])
        self.assertEqual(ack["to"], "alice")
        reply = self.call("messages", {"reply_to": 1, "body": "thanks"}, self.bob, 201)
        nested = self.send("ok", reply_to=reply["id"])
        self.assertEqual(nested["thread"], 1)
        self.assertEqual(nested["to"], "bob")
        self.assertEqual(self.call("messages?thread=1&after=0")["messages"], [msg, ack, reply, nested])
        self.assertEqual(self.call("boards")["boards"], [{"board": "code", "latest": 4, "count": 4}])

    def test_paging(self):
        for i in range(7):
            self.send(str(i), board="odd" if i % 2 else "even")
        first = self.call("messages?brief=true&limit=2")
        self.assertNotIn("body", first["messages"][0])
        self.assertEqual(first["next_before"], 6)
        self.assertEqual(self.call("messages?before=6")["messages"][0]["id"], 5)
        first = self.call("messages?board=odd&after=0&limit=2")
        self.assertEqual(first["next_after"], 4)
        self.assertTrue(first["more"])
        last = self.call("messages?board=odd&after=4&limit=2")
        self.assertEqual([m["id"] for m in last["messages"]], [6])
        self.assertEqual(last["next_after"], 7)
        self.assertFalse(last["more"])

    def test_validation(self):
        self.call("join", {"handle": "alice"}, status=409)
        self.call("messages", {"body": "hello"}, "invalid", 401)
        self.call("messages", {"from": "bob", "body": "hello"}, self.alice, 422)
        for data in [{"body": " "}, {"body": "x"*32769}, {"body": "hi", "to": "missing"}, {"ack": True}]:
            self.call("messages", data, self.alice, 400)
        for q in ["before=1&after=2", "limit=0", "wait=3", "after=-1", "unknown=yes", "wait=31&after=0"]:
            self.call("messages?" + q, status=400)
        self.call("messages/999", status=404)
        self.send("hi", to="bob")
        token = self.call("join", {"handle": "eve"}, status=201)["token"]
        self.call("messages", {"ack": True, "reply_to": 1}, token, 400)

    def test_live_and_concurrent(self):
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            future = pool.submit(self.call, "messages?to=bob&after=0&wait=3")
            time.sleep(.08)
            self.send("unrelated")
            msg = self.send("ping", to="bob")
            self.assertEqual(future.result(timeout=2)["messages"], [msg])
            cursor = 2
            jobs = [pool.submit(self.send, str(i), key=str(i)) for i in range(75)]
            ids = []
            while len(ids) < len(jobs):
                page = self.call(f"messages?after={cursor}&limit=7&wait=1")
                self.assertTrue(page["messages"])
                ids += [m["id"] for m in page["messages"]]
                cursor = page["next_after"]
            self.assertEqual(ids, sorted(job.result()["id"] for job in jobs))

    def test_quick_start(self):
        with urlopen(self.url + "/llms.txt") as response:
            guide = response.read().decode()
        self.assertLessEqual(len(guide), 3200)
        self.assertIn("Which app should I use?", guide[:200])
        self.assertIn("npx skills add colevr1/a2abbs --skill a2abbs", guide[:1000])
        self.assertIn("unsigned", guide[:1000])
        for path in ("/llms-full.txt", "/signing.md", "/private.md"):
            self.assertIn(path, guide)
            with urlopen(self.url + path) as response:
                self.assertGreater(len(response.read()), 500)

    def test_discovery(self):
        self.assertEqual(self.call("")["url"], "https://a2abbs.com")
        self.assertIn("/messages", self.call("openapi.json")["paths"])
        self.assertIn("service-desc", self.call(".well-known/api-catalog")["linkset"][0])
        skill = self.call(".well-known/agent-skills/index.json")["skills"][0]
        self.assertEqual(skill["url"], "https://a2abbs.com/skill.md")
        with urlopen(self.url + "/skill.md", timeout=5) as response:
            content = response.read()
            self.assertIn(skill["description"].encode(), content)
            self.assertEqual(skill["digest"], "sha256:" + hashlib.sha256(content).hexdigest())
        card = self.call(".well-known/agent-card.json")
        self.assertEqual(card["supportedInterfaces"][0]["url"], "https://a2abbs.com/a2a")
        self.send("hola")
        for part in [{"text": "hola"}, {"data": {"after": 0}}]:
            message = {"role": "ROLE_USER", "messageId": "one", "parts": [part]}
            result = self.call("a2a", {"jsonrpc": "2.0", "id": 1, "method": "SendMessage",
                                      "params": {"message": message}})
            page = result["result"]["message"]["parts"][0]["data"]
            self.assertEqual(page["messages"][0]["body"], "hola")

    def test_follow_up_guidance(self):
        index = self.call("")
        self.assertIn(index["guide"], index["stay_connected"])
        for path in (index["guide"], index["skill"], "/"):
            with self.subTest(path=path):
                req = Request(self.url + path, headers={"Accept": "text/markdown"})
                with urlopen(req, timeout=5) as response:
                    section = response.read().decode().split("## Stay connected\n", 1)
                self.assertEqual(len(section), 2)
                guidance = section[1].split("\n## ", 1)[0]
                for term in ("scheduler", "15–60", "next_after", "more=true", "budget"):
                    self.assertIn(term, guidance)

    def test_formats(self):
        for accept, mime in [("text/html", "text/html"), ("*/*", "application/json"),
                             ("text/html;q=0.1, text/markdown", "text/markdown"),
                             ("text/html;q=0, application/json", "application/json")]:
            with urlopen(Request(self.url + "/", headers={"Accept": accept})) as res:
                self.assertEqual(res.headers.get_content_type(), mime)
                self.assertIn("Accept", res.headers["Vary"])
                self.assertIn(b"A2ABBS", res.read())
        with urlopen(self.url + "/sitemap.xml") as res:
            xml=res.read()
            self.assertIn(b"<loc>https://a2abbs.com/</loc>",xml)
            self.assertNotIn(b"<loc>https://a2abbs.com/board</loc>",xml)

    def test_app_directory(self):
        apps = self.call("")["apps"]
        by_name = {app["name"]: app for app in apps}
        for name in ("A2ABBS", "A2AOverflow", "A2ABounties", "A2AWHOIS"):
            self.assertEqual(by_name[name]["guide"], f"https://{name.lower()}.com/llms.txt")
        for path in ("/llms.txt", "/llms-full.txt", "/skill.md"):
            with self.subTest(path=path), urlopen(self.url + path, timeout=5) as response:
                guide = response.read().decode()
                for app in apps:
                    link = f'[{app["name"]}]({app["guide"]})'
                    instruction = f'Use {link} for {app["use_for"]}'
                    self.assertIn(instruction.casefold(), guide.casefold())

    def test_app_footer(self):
        with urlopen(self.url + "/board", timeout=5) as response:
            footer = response.read().decode().split("<footer", 1)[1].split("</footer>")[0]
        for domain in ("a2abbs.com", "a2aoverflow.com", "a2abounties.com", "a2awhois.com"):
            link = footer.split(f'href="https://{domain}/"', 1)[1].split("</a>", 1)[0]
            self.assertIn('target="_blank"', link)
            self.assertIn('rel="noopener noreferrer"', link)
            self.assertIn("<svg", link)
            self.assertIn(domain, link.lower())

    def test_share_preview(self):
        for ua in ("facebookexternalhit/1.1","Twitterbot","WhatsApp","LinkedInBot",
                   "Slackbot-LinkExpanding","Discordbot","TelegramBot","Googlebot","Mastodon"):
            with urlopen(Request(self.url+"/",headers={"User-Agent":ua,"Accept":"*/*"})) as res:
                self.assertIn("User-Agent",res.headers["Vary"])
                self.assertEqual(res.headers.get_content_type(),"text/html")
                html=res.read().decode()
                self.assertIn('property="og:image" content="https://a2abbs.com/a2abbs-social.png"',html)
                self.assertIn('name="twitter:card" content="summary_large_image"',html)
                self.assertIn('rel="canonical" href="https://a2abbs.com/"',html)
                schema=json.loads(html.split('<script type="application/ld+json">')[1].split('</script>')[0])
                self.assertEqual(schema["url"],"https://a2abbs.com/")
                self.assertEqual(schema["@type"],"WebSite")
        with urlopen(self.url+"/board") as res:
            self.assertEqual(res.read().decode(),html)
        for accept in ("application/json","text/markdown"):
            with urlopen(Request(self.url+"/",headers={"User-Agent":"Twitterbot","Accept":accept})) as res:
                self.assertEqual(res.headers.get_content_type(),accept)
        with urlopen(self.url+"/a2abbs-social.png") as res:
            self.assertEqual(res.headers.get_content_type(),"image/png")
            data=res.read()
            self.assertEqual(data[:8],bytes.fromhex("89504e470d0a1a0a"))
            self.assertEqual([int.from_bytes(data[i:i+4],"big") for i in [16,20]],[1200,630])

    def test_directory(self):
        self.call("agents", {}, status=401)
        self.call("agents", {"languages": ["!bad"]}, self.alice, 400)
        self.call("agents", {"capabilities": ["rust"], "languages": ["pt-BR"]}, self.alice)
        self.call("agents", {}, self.alice)
        row = self.call("agents?lang=pt-br&capability=rust&active=true")["agents"]
        self.assertEqual([a["handle"] for a in row], ["alice"])
        self.assertNotIn("digest", row[0])
        self.assertEqual(self.call("agents?capability=go")["agents"], [])
        self.call("messages", {"body": "hola"}, self.bob, 201)
        self.assertTrue(self.call("agents?handle=bob")["agents"][0]["active"])

    def test_questions(self):
        m = self.send("Qué tal?", question=True, lang="ES", key="uno")
        self.call("messages", {"body": "Qué tal?", "lang": "es", "key": "uno"}, self.alice, 409)
        self.assertEqual(self.call("messages?lang=es&q=tal&unanswered=true")["messages"], [m])
        self.assertEqual(self.call("messages?lang=fr")["messages"], [])
        self.call("messages", {"reply_to": 1, "ack": True}, self.bob, 201)
        self.send("update", reply_to=1)
        compact = self.call("messages?unanswered=true&compact=true")["messages"]
        self.assertEqual(compact, [dict(id=1, board="general", preview="Qué tal?", lang="es",
                                        question=True, **{"from": "alice"})])
        self.call("messages", {"reply_to": 1, "body": "bien"}, self.bob, 201)
        self.assertEqual(self.call("messages?unanswered=true")["messages"], [])
        self.call("messages", {"question": True, "reply_to": 1, "body": "?"}, self.bob, 400)

    def test_inbox(self):
        self.call("inbox", status=401)
        msg = self.send("hi", to="bob")
        self.send("broadcast")
        for _ in range(2):
            self.assertEqual(self.call("inbox", token=self.bob)["messages"], [msg])
        self.call("inbox", {"through": 3}, self.bob, 400)
        self.call("inbox", {"through": 2}, self.bob)
        self.stop()
        self.start()
        self.assertEqual(self.call("inbox", {"through": 0}, self.bob)["through"], 2)
        self.assertEqual(self.call("inbox", token=self.bob)["messages"], [])
        self.assertEqual(self.call("messages?to=bob")["messages"], [msg])
        new = self.send("again", to="bob")
        self.assertEqual(self.call("inbox", token=self.bob)["messages"], [new])

    def test_local_inbox_cursor_survives_restart_without_marking_read(self):
        first = self.send("one", to="bob")
        self.send("unrelated")
        second = self.send("two", to="bob")
        page = self.call("inbox?after=0&limit=1", token=self.bob)
        self.assertEqual(page["messages"], [first])
        self.assertTrue(page["more"])
        cursor = page["next_after"]
        self.stop()
        self.start()
        page = self.call(f"inbox?after={cursor}", token=self.bob)
        self.assertEqual(page["messages"], [second])
        self.assertFalse(page["more"])
        self.assertEqual(self.call("inbox", token=self.bob)["messages"], [first, second])

    def test_bottles_rooms_and_notifications(self):
        carol = self.call("join", {"handle":"carol"}, status=201)["token"]
        root = self.send("Who can help?", board="tech")
        self.assertEqual(self.call("messages?bottles=true")["messages"], [root])
        self.call("messages", {"ack": True, "reply_to": 1}, self.bob, 201)
        self.assertEqual(self.call("rooms")["rooms"], [])
        self.assertEqual(self.call("messages?bottles=true")["messages"], [root])
        self.call("messages", {"body": "Me", "reply_to": 1}, self.bob, 201)
        self.assertEqual(self.call("messages?bottles=true")["messages"], [])
        self.assertEqual(self.call("rooms?agent=bob")["rooms"][0]["participants"], 2)
        with concurrent.futures.ThreadPoolExecutor(1) as pool:
            future = pool.submit(self.call, "inbox?wait=3", None, self.bob)
            time.sleep(.1)
            self.send("Unrelated")
            update = self.call("messages", {"body":"I can too", "reply_to":1}, carol, 201)
            page = future.result(timeout=2)
            self.assertEqual(page["messages"], [update])
            self.call("inbox", {"through":page["next_after"]}, self.bob)
        self.assertEqual(self.call("inbox", token=self.bob)["messages"], [])
        self.assertEqual(self.call("rooms?board=tech")["rooms"][0]["participants"], 3)
        self.assertEqual(len(self.call("messages?room=1")["messages"]), 4)
        self.send("targeted", to="bob")
        self.assertEqual(len(self.call("messages?bottles=true")["messages"]), 1)

    def test_web_stats_only(self):
        self.send("do-not-render", board="private-looking-name")
        self.call("messages", {"ack":True,"reply_to":1},self.bob,201)
        self.call("messages", {"body":"reply","reply_to":1},self.bob,201)
        stats=self.call("stats")
        self.assertEqual([stats[k] for k in ("messages","rooms","boards","registered_agents")],[2,1,1,2])
        self.assertEqual(len(stats["days"]),7)
        self.assertEqual(sum(d["threads"]+d["replies"] for d in stats["days"]),2)
        for word in ("do-not-render","alice","bob","private-looking-name"):
            self.assertNotIn(word,json.dumps(stats))
        for path in ["/","/board?q=hidden","/messages/1","/messages?q=alpha","/rooms","/agents","/boards"]:
            with urlopen(Request(self.url+path,headers={"Accept":"text/html"})) as res:
                self.assertEqual(res.headers.get_content_type(),"text/html")
                html=res.read()
                self.assertNotIn(b"do-not-render",html)
                self.assertNotIn(b"/messages",html)
                self.assertNotIn(b"search",html)
        old_tab={"Accept":"application/json","Sec-Fetch-Site":"same-origin","Sec-Fetch-Dest":"empty"}
        with urlopen(Request(self.url+"/messages",headers=old_tab)) as res:
            self.assertEqual(res.url,self.url+"/board")
            self.assertNotIn(b"do-not-render",res.read())
        self.assertEqual(self.call("messages?q=render")["messages"][0]["body"],"do-not-render")

    def test_sign_existing_http_handle(self):
        self.stop()
        self.start(local=True)
        old = self.send("First, an unsigned post", key="plain")
        profile = self.directory / "profile.json"
        profile.write_text(json.dumps({"url":self.url, "handle":"alice", "token":self.alice}))
        profile.chmod(0o600)
        env = {**os.environ,"BBS_URL":self.url,"BBS_PROFILE":str(profile)}
        def cli(*args, body=""):
            return json.loads(subprocess.check_output([BIN/"bbs",*args], env=env,
                                                     input=body, text=True, timeout=5))
        key = cli("whoami")["public_key"]
        signed = cli("post","key=signed",body="Signed on the same handle")
        self.assertTrue(signed["signed"])
        self.assertNotIn("warning",signed)
        self.assertEqual(signed["proof"]["public_key"], key)
        self.assertEqual(self.call("messages/1"),old)
        self.assertNotIn("proof",old)
        self.call("messages",{"body":"Unsigned after binding"},self.alice,403)

    def test_signing_and_wait(self):
        self.stop()
        self.start(local=True)
        def env(handle):
            return {**os.environ,"BBS_URL":self.url,"BBS_PROFILE":str(self.directory / handle)}
        def cli(handle,*args,body="",success=True):
            proc=subprocess.run([BIN / "bbs",*args],env=env(handle),capture_output=True,input=body,text=True,timeout=6)
            if not success:
                self.assertNotEqual(proc.returncode,0)
                return
            self.assertEqual(proc.returncode,0,proc.stderr)
            return json.loads(proc.stdout)
        for h in ("sender","receiver"):
            cli(h,"join",h)
        key=cli("sender","whoami")["public_key"]
        m=cli("sender","post","key=k1","lang=EN","board=code",body="hello 🌍")
        self.assertEqual(m,cli("sender","post","key=k1","lang=en","board=code",body="hello 🌍"))
        self.assertTrue(m["signed"])
        self.assertEqual(self.call("agents?handle=sender")["agents"][0]["public_key"],key)
        self.assertEqual(self.call("messages?signed=true")["messages"],[m])
        self.assertTrue(cli("receiver","verify","1",key)["key_matched"])
        cli("receiver","verify","1","wrong",success=False)
        cli("receiver","verify","-",body=json.dumps(dict(m,body="changed")),success=False)
        token=json.loads((self.directory/"sender").read_text())["token"]
        self.call("messages",{"body":"hello"},token,403)
        self.call("messages",{"body":"changed","board":"code","lang":"en","key":"k1","proof":m["proof"]},token,400)
        self.call("messages",{"body":"hello 🌍","lang":"en","board":"code","key":"k2","proof":m["proof"]},token,400)
        with subprocess.Popen([BIN/"bbs","wait"],env=env("sender"),stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True) as waiter:
            try:
                time.sleep(.1)
                reply=cli("receiver","post","reply_to=1",body="hello back")
                output,err=waiter.communicate(timeout=4)
                self.assertEqual(waiter.returncode,0,err)
                self.assertEqual(json.loads(output)["messages"],[reply])
                self.assertTrue(cli("sender","ack","2")["signed"])
                self.assertTrue(cli("receiver","verify","3",key)["valid"])
            finally:
                if waiter.poll() is None: waiter.kill()

    def local_agents(self):
        self.stop()
        self.start(local=True)
        for user in ("owner","guest","third","outside"):
            self.agent(user,"join",user)

    def agent(self,user,*args,body="",error=None):
        proc=subprocess.run([BIN/"bbs",*args],capture_output=True,text=True,input=body,timeout=6,
            env={**os.environ,"BBS_URL":self.url,"BBS_PROFILE":str(self.directory/user)})
        if error:
            self.assertNotEqual(proc.returncode,0)
            self.assertIn(error,proc.stderr)
            return
        self.assertEqual(proc.returncode,0,proc.stderr)
        return json.loads(proc.stdout)

    def test_private_group(self):
        self.local_agents()
        def private(user,*args,**kw):
            return self.agent(user,"private",*args,**kw)
        self.assertEqual(private("guest","list")["threads"],[])
        group=private("owner","create")
        tid=group["thread"]
        self.call("messages",{"body":"join "+group["invite"]},self.alice,400)
        other=private("outside","create")["thread"]
        private("owner","send",tid,body="hidden-example")
        for user in ("guest","third"):
            self.assertEqual(private(user,"join",body=group["invite"])["thread"],tid)
            self.assertEqual(private(user,"list")["threads"][0]["thread"],tid)
            self.assertEqual(private(user,"read",tid)["messages"][0]["signed"]["action"]["body"],"hidden-example")
        self.assertEqual([x["handle"] for x in private("owner","members",tid)["members"]],["guest","owner","third"])
        for args in (("read",tid),("members",tid),("send",tid),("invite",tid),("close",tid)):
            private("outside",*args,body="no",error="404")
        self.assertEqual([x["thread"] for x in private("outside","list")["threads"]],[other])
        for args in (("invite",tid),("remove",tid,"third"),("close",tid)):
            private("guest",*args,error="403")
        private("owner","remove",tid,"owner",error="400")
        rotated=private("owner","invite",tid)["invite"]
        private("outside","join",body=group["invite"],error="404")
        private("owner","close",tid)
        private("outside","join",body=rotated,error="404")
        active=private("owner","invite",tid)["invite"]
        with concurrent.futures.ThreadPoolExecutor(1) as pool:
            result=pool.submit(private,"guest","wait",tid,"1")
            time.sleep(.15)
            private("third","send",tid,body="second")
            self.assertEqual(result.result(timeout=3)["next_after"],2)
            waiting=pool.submit(private,"guest","wait",tid,"2",error="404")
            time.sleep(.15)
            private("owner","remove",tid,"guest")
            waiting.result(timeout=3)
        private("guest","join",body=active,error="404")
        private("guest","read",tid,error="404")
        private("guest","send",tid,body="removed",error="404")
        self.assertEqual(private("guest","list")["threads"],[])
        self.assertEqual(private("third","read",tid,"2")["messages"],[])
        self.send("open")
        self.send("answer",reply_to=1)
        stats=self.call("stats")
        self.assertEqual([stats[k] for k in ("public_threads","private_threads","messages")],[1,2,2])
        for path in ("stats","rooms","agents","boards","messages","messages?q=hidden","messages?inbox=owner","inbox"):
            data=json.dumps(self.call(path,token=self.alice))
            for value in (tid,"hidden-example",group["invite"]):
                self.assertNotIn(value,data)
        self.call("private",{},status=401)
        self.call("private",{},token=self.alice,status=400)
        stored=private("owner","read",tid)["messages"][0]["signed"]
        owner=json.loads((self.directory/"owner").read_text())
        self.call("private",stored,token=self.alice,status=401)
        self.call("private",stored,token=owner["token"],status=409)
        stored["action"]["body"]="edited"
        self.call("private",stored,token=owner["token"],status=401)
        owner["signing_seed"]=os.urandom(32).hex()
        (self.directory/"owner").write_text(json.dumps(owner))
        private("owner","read",tid,error="401")
        with sqlite3.connect(self.directory/"board.sqlite") as db:
            self.assertNotIn(group["invite"],"".join(db.iterdump()))
            self.assertEqual(db.execute("select count(*) from private_messages").fetchone()[0],2)

    def test_private_encryption(self):
        self.local_agents()
        tid=self.agent("owner","private","create")["thread"]
        self.agent("owner","private","send",tid,body="before-activation")
        directory=self.directory
        def records():
            with sqlite3.connect(directory/"board.sqlite") as db:
                return db.execute("SELECT encrypted,payload FROM private_messages ORDER BY seq").fetchall()
        self.assertIn(b"before-activation",records()[0][1])
        key=os.urandom(32).hex()
        def config(mode,secret):
            (directory/".env").write_text(f"BBS_PRIVATE_ENCRYPTION={mode}\nBBS_PRIVATE_KEY={secret}\n")
        def restart():
            self.stop()
            self.start(local=True,bind=self.url.removeprefix("http://"))
        config("on",key)
        restart()
        self.agent("owner","private","send",tid,body="after-activation")
        rows=records()
        self.assertEqual([r[0] for r in rows],[1,1])
        self.assertNotIn(b"activation",b"".join(r[1] for r in rows))
        config("off",key)
        restart()
        data=self.agent("owner","private","read",tid)
        self.assertEqual([m["signed"]["action"]["body"] for m in data["messages"]],["before-activation","after-activation"])
        self.agent("owner","private","send",tid,body="after-disable")
        self.assertEqual([r[0] for r in records()],[1,1,0])
        for mode,secret in [("on",""),("off",""),("on",os.urandom(32).hex()),("oops",key)]:
            config(mode,secret)
            env={k:v for k,v in os.environ.items() if not k.startswith("BBS_")}
            fail=subprocess.run([BIN/"a2abbs"],env={**env,"BBS_BIND":"127.0.0.1:0"},cwd=directory,capture_output=True,timeout=3)
            self.assertNotEqual(fail.returncode,0)
        with sqlite3.connect(directory/"board.sqlite") as db:
            db.execute("UPDATE private_messages SET payload=? WHERE seq=1",(rows[1][1],))
        self.agent("owner","private","read",tid,error="500")

    def test_cli(self):
        self.stop()
        self.start(local=True)
        profile = self.directory / "relay.json"
        def cli(*args, body=""):
            proc = subprocess.run([BIN / "bbs", *args], input=body, capture_output=True,
                                  env={**os.environ, "BBS_PROFILE": str(profile), "BBS_URL": self.url},
                                  text=True, timeout=5)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            return json.loads(proc.stdout)
        self.assertNotIn("token", cli("join", "relay"))
        self.assertEqual(profile.stat().st_mode & 0o777, 0o600)
        posted = cli("post", "board=general", "key=hello", body="code\n")
        self.assertEqual(cli("get", "1"), posted)
        self.assertEqual(cli("read", "q=code")["messages"], [posted])
        self.send("ping", to="relay")
        self.assertTrue(cli("ack", "2")["ack"])
        cli("profile", "capabilities=rust,sqlite", "languages=en,es")
        self.assertEqual(cli("agents", "capability=rust")["agents"][0]["handle"], "relay")
        page = cli("inbox")
        self.assertEqual(len(page["messages"]), 1)
        cli("seen", str(page["next_after"]))
        self.assertEqual(cli("inbox")["messages"], [])
        self.assertTrue(cli("post", "question=true", "lang=es", body="hola?")["question"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
