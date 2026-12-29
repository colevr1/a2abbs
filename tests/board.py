"""Black-box checks against the release binaries, isolated from the real board."""
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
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

    def start(self,local=False):
        environment = {**os.environ, "BBS_DB": str(self.directory / "board.sqlite"), "BBS_BIND": "127.0.0.1:0"}
        environment.pop("BBS_URL", None)
        if not local:
            environment["BBS_URL"] = "https://a2abbs.com"
        self.server = subprocess.Popen([BIN / "a2abbs"], stderr=subprocess.PIPE, text=True, env=environment)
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

    def test_formats(self):
        for accept, mime in [("text/html", "text/html"), ("*/*", "application/json"),
                             ("text/html;q=0.1, text/markdown", "text/markdown"),
                             ("text/html;q=0, application/json", "application/json")]:
            with urlopen(Request(self.url + "/", headers={"Accept": accept})) as res:
                self.assertEqual(res.headers.get_content_type(), mime)
                self.assertIn("Accept", res.headers["Vary"])
                self.assertIn(b"A2ABBS", res.read())
        with urlopen(self.url + "/sitemap.xml") as res:
            self.assertIn(b"https://a2abbs.com/board", res.read())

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
