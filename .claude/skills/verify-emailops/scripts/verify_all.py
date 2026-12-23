#!/usr/bin/env python3
"""Full verification of EmailOps, one run, every test layer, results per feature.

    verify_all.py [--tier quick|full] [--skip layer,...] [--only layer,...]

Layers, in order: git, static, rust, vitest, contract, e2e, oracle, evals, perf.
`quick` skips e2e, oracle and the model-backed evals (chat, translation). Writes <run>/results.json (normalised test
records + layer log) and <run>/layers/*.raw; report_all.py renders it.
"""
import argparse, collections, json, os, re, shutil, subprocess, sys, time, datetime, pathlib

HERE = pathlib.Path(__file__).resolve().parent
SKILL = HERE.parent
REPO = SKILL.parents[2]
MANIFEST = json.loads((SKILL / "features.json").read_text())
NODE_BIN = pathlib.Path.home() / ".nvm/versions/node/v22.23.1/bin"
ENV = dict(os.environ, PATH=f"{NODE_BIN}:{os.environ['PATH']}")

ap = argparse.ArgumentParser()
ap.add_argument("--tier", default="full", choices=["quick", "full"])
ap.add_argument("--skip", default="")
ap.add_argument("--only", default="")
args = ap.parse_args()
skip = set(filter(None, args.skip.split(",")))
only = set(filter(None, args.only.split(",")))
if args.tier == "quick":
    skip |= {"e2e", "oracle", "evals", "forms", "lenses", "translation"}

stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
DEMO_DIR = REPO / ".emailops-demo-data"
RUN = REPO / "src-tauri/reports/verify" / f"{stamp}-full"
LAYERS = RUN / "layers"; LAYERS.mkdir(parents=True)
(REPO / "src-tauri/reports/verify/current-full").unlink(missing_ok=True)
(REPO / "src-tauri/reports/verify/current-full").symlink_to(RUN)

records = []   # normalised tests
layers = []    # layer log
meta = {"started": datetime.datetime.now().isoformat(timespec="seconds"), "tier": args.tier, "run_dir": str(RUN)}

def log(msg): print(f"[{datetime.datetime.now():%H:%M:%S}] {msg}", flush=True)
def sh(cmd, cwd=REPO, timeout=3600, env=None):
    p = subprocess.run(cmd, cwd=cwd, shell=isinstance(cmd, str), capture_output=True, text=True, timeout=timeout, env=env or ENV)
    return p.returncode, p.stdout, p.stderr
def add(feature, typ, name, status, detail="", duration_ms=None, desc="", **evidence):
    records.append({"feature": feature, "type": typ, "name": name, "status": status, "detail": detail[:2000], "duration_ms": duration_ms, "desc": desc[:400], "evidence": evidence})
def enabled(layer): return layer not in skip and (not only or layer in only)
def layer_run(name, fn):
    if not enabled(name):
        layers.append({"layer": name, "status": "skipped"}); log(f"skip {name}"); return
    t0 = time.time(); log(f"layer {name} …")
    try:
        fn(); status = "ok"; err = ""
    except Exception as e:  # a broken layer is a result, not a crash
        status = "error"; err = f"{type(e).__name__}: {e}"; log(f"layer {name} ERROR {err}")
        add("Transversal", "static", f"capa {name}", "fail", err)
    layers.append({"layer": name, "status": status, "seconds": round(time.time() - t0, 1), "error": err})
    log(f"layer {name} done ({time.time() - t0:.0f}s)")

# ---------- descriptions ----------
RUST_TEST_RE = re.compile(r"((?:^[ \t]*//[^\n]*\n)*)[ \t]*#\[(?:tokio::)?test[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*(?:pub )?(?:async )?fn ([A-Za-z0-9_]+)", re.M)
def rust_module(path):
    """src-relative file path → module path. Only a final `/mod` is dropped: `ai/model_manager` keeps its name."""
    return re.sub(r"/mod$", "", re.sub(r"\.rs$", "", path).replace("src-tauri/", "").replace("src/", "")).replace("/", "::")
def humanize(name): return name.replace("_", " ").strip().capitalize()
def rust_doc_index():
    """test fn → [(module_of_file, description)] from the comment block right above #[test]."""
    idx = collections.defaultdict(list)
    for base in (REPO / "src-tauri/src", REPO / "src-tauri/tests"):
        for f in base.rglob("*.rs"):
            rel = f.relative_to(REPO / "src-tauri")
            mod = rust_module(str(rel)).replace("lib", "")
            text = f.read_text(errors="replace")
            for m in RUST_TEST_RE.finditer(text):
                comment = " ".join(l.strip().lstrip("/").strip() for l in m.group(1).splitlines() if l.strip())
                idx[m.group(2)].append((mod, (comment or humanize(m.group(2)))[:300]))
    return idx
RUST_DOCS = rust_doc_index()
GEN = {"rust": {}, "vitest": {}}
for f in sorted((SKILL / "descriptions").glob("*.json")):
    try:
        d = json.loads(f.read_text())
        for k in GEN: GEN[k].update(d.get(k, {}))
    except Exception as e:
        print(f"descriptions: {f.name} ignored ({e})")
GEN_RUST_BY_FN = collections.defaultdict(list)
for key, desc in GEN["rust"].items():
    file, _, fn = key.rpartition("::")
    mod = rust_module(file)
    GEN_RUST_BY_FN[fn].append((mod, desc))
def rust_desc(path):
    fn = path.split("::")[-1]
    gen = GEN_RUST_BY_FN.get(fn) or []
    for mod, d in gen:
        if mod and (path.startswith(mod) or path.startswith(mod.replace("lib::", ""))): return d
    if len(gen) == 1: return gen[0][1]
    cands = RUST_DOCS.get(fn) or []
    for mod, d in cands:
        if mod and path.startswith(mod): return d
    return cands[0][1] if cands else humanize(fn)
VITEST_HEADER = {}
def vitest_desc(rel, full_name, title=None, ancestors=None):
    # Keyed by the leaf title; older batches wrote `describe > title`, so try that too.
    gen = (GEN["vitest"].get(f"{rel}::{title}") or GEN["vitest"].get(f"{rel}::{' > '.join([*(ancestors or []), title])}")) if title else None
    if gen: return gen
    if rel not in VITEST_HEADER:
        text = (REPO / rel).read_text(errors="replace")
        m = re.match(r"\s*((?://[^\n]*\n)+)", text)
        VITEST_HEADER[rel] = " ".join(l.strip().lstrip("/").strip() for l in m.group(1).splitlines()) [:300] if m else ""
    head = VITEST_HEADER[rel]
    return f"{full_name}" + (f" — {head}" if head else "")

# ---------- attribution ----------
FEATURES = MANIFEST["features"]
def feature_for_rust(path):
    # Longest prefix wins (as for vitest), so `db::emails::search` can belong to a
    # different feature than `db::emails` whatever the order of the manifest.
    best = None
    for f in FEATURES:
        for pref in f.get("rust", []):
            if (path.startswith(pref + "::") or path == pref) and (best is None or len(pref) > len(best[0])): best = (pref, f["name"])
    return best[1] if best else "Transversal"
def feature_for_integration(name):
    # A test listed by its full name wins over every keyword; then the first feature with a keyword in it.
    # The added underscores let `_cli_` match the word and not `http_client`.
    low = name.lower(); padded = f"_{low}_"
    for f in [dict(MANIFEST["transversal"], name="Transversal"), *FEATURES]:
        if low in f.get("integration_names", []): return f["name"]
    for f in FEATURES:
        if any(k in padded for k in f.get("integration_names", [])): return f["name"]
    return "Transversal"
def feature_for_vitest(file):
    rel = os.path.relpath(file, REPO) if os.path.isabs(file) else file
    best = None
    for f in FEATURES:
        for pref in f.get("vitest", []):
            if rel.startswith(pref) and (best is None or len(pref) > len(best[0])): best = (pref, f["name"])
    return best[1] if best else "Transversal"
def feature_for_e2e(feature, step):
    key = f"{feature}/{step}"
    for f in FEATURES:
        for pat in f.get("e2e", []):
            if pat == feature or key.startswith(pat): return f["name"]
    return "Transversal"
def feature_for_eval(case_id):
    for f in FEATURES:
        for pat in f.get("evals", []):
            if re.search(pat, case_id): return f["name"]
    return "Chat con el buzón"
def is_contract(kind, name):
    return any(re.search(p, name) for p in MANIFEST["contract"].get(kind, []))

# ---------- layers ----------
def db_facts():
    demo = DEMO_DIR / "emailops.db"
    if not demo.exists(): return {}
    def q(sql):
        p = subprocess.run(["sqlite3", "-readonly", str(demo), sql], capture_output=True, text=True); return p.stdout.strip()
    return {"path": str(demo.relative_to(REPO)), "accounts": q("select count(*) from accounts where enabled=1"), "emails": q("select count(*) from emails where is_deleted=0"),
            "threads": q("select count(distinct thread_id) from emails"), "tags": q("select count(*) from email_tags"), "events": q("select count(*) from calendar_events"),
            "tasks": q("select count(*) from pending_tasks"), "drafts": q("select count(*) from drafts"), "embeddings": q("select count(*) from embedding_chunks")}
def layer_git():
    meta["db"] = {
        "demo": db_facts(),
        "by_type": {"unit": "BD en memoria creada por las migraciones (`Database::new_for_testing`) o sin BD", "integration": "BD en memoria + FakeEmailProvider", "contract": "BD demo (doctor de la CLI) y BD en memoria (paridad de esquema)",
                    "e2e": "BD demo sintética", "ui": "BD demo sintética", "oracle": "BD demo sintética, leída también por SQL", "eval": "BD demo sintética (conversaciones desechables)", "static": "ninguna", "perf": "BD demo sintética"},
    }
    rc, top, _ = sh(["git", "rev-parse", "--show-toplevel"])
    rc, br, _ = sh(["git", "branch", "--show-current"])
    rc, c, _ = sh(["git", "log", "-1", "--format=%h %s (%ci)"])
    rc, st, _ = sh(["git", "status", "--short"])
    meta.update(worktree=top.strip(), branch=br.strip(), commit=c.strip(), dirty=[l for l in st.splitlines() if l.strip()])

def layer_static():
    checks = [
        ("tsc --noEmit", "npx tsc --noEmit", "fail"),
        ("biome (errores)", "node_modules/.bin/biome check src/ --diagnostic-level=error", "fail"),
        ("literales JSX fuera de i18n", "node scripts/check-jsx-literals.mjs", "fail"),
        ("claves i18n usadas vs catálogos", "npm run -s i18n:check", "fail"),
        ("cargo fmt --check", "cargo fmt --manifest-path src-tauri/Cargo.toml -- --check", "fail"),
        ("clippy (flags de CI)", "cargo clippy --manifest-path src-tauri/Cargo.toml --no-default-features --tests -- -D warnings", "fail"),
        ("clippy (escritorio, flags de CI)", "cargo clippy --manifest-path src-tauri/Cargo.toml --no-default-features --features desktop --tests -- -D warnings", "fail"),
        ("tablas del backup al día con las migraciones", "uv run --no-project scripts/check_backup_tables.py", "fail"),
        # The scripts the other gates, the release and the worktrees rely on, then the skills' own helpers.
        ("tests de scripts/ (pytest)", "uv run --no-project --with pytest --with pyyaml pytest -q scripts/tests", "fail"),
        ("tests de los scripts de verificación", "cd .claude/skills/verify-emailops/scripts && python3 -m unittest -q && cd ../../maintain-verification/scripts && python3 -m unittest -q", "fail"),
        ("tests de los scripts de analyze-bug-patterns", "cd .claude/skills/analyze-bug-patterns/scripts && python3 -m unittest -q", "fail"),
        ("tests de los validadores de security-audit", "cd .claude/skills/security-audit && node --test", "fail"),
        ("ids deterministas de la BD demo", "cd scripts && python3 -m unittest -q test_generate_demo_db", "fail"),
        # Published docs: structure, quoted labels and paths, and full claim coverage.
        # The per-claim verification itself is `make docs-check` (maintain-docs skill).
        ("docs: estructura en los 4 idiomas", "bash scripts/check-docs-parity.sh", "fail"),
        ("docs: etiquetas de UI citadas", "bash scripts/check-docs-labels.sh", "fail"),
        ("docs: rutas de fichero citadas", "uv run --no-project scripts/check-docs-paths.py", "fail"),
        ("docs: cobertura completa de afirmaciones", "uv run --no-project scripts/check-docs-claims.py", "fail"),
        ("cargo audit", "cargo audit --file src-tauri/Cargo.lock", "info"),
        ("npm audit (high/critical)", "npm audit --audit-level=high", "info"),
    ]
    for name, cmd, sev in checks:
        t0 = time.time(); rc, out, err = sh(cmd)
        text = (out + err).strip(); tail = "\n".join(text.splitlines()[-40:])
        status = "ok" if rc == 0 else ("info" if sev == "info" else "fail")
        (LAYERS / f"static-{re.sub('[^a-z0-9]+', '-', name.lower())}.txt").write_text(text)
        add("Transversal", "static", name, status, "" if rc == 0 else tail, int((time.time() - t0) * 1000), desc=f"Comando: {cmd}", trace=tail if rc else "")

RUST_TEST = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)")
def layer_rust():
    # Merge the streams in order: the "Running unittests/tests/…" headers go to stderr
    # and are what tells a unit test from an integration test.
    # `--features cli`: the CLI module (and its own tests) only compiles with it, and
    # it is the feature set `make cli-demo` builds for the contract and eval layers.
    rc, out, err = sh("cargo test --manifest-path src-tauri/Cargo.toml --features cli 2>&1", timeout=3600)
    text = out; (LAYERS / "rust.raw").write_text(text)
    # failure traces: "---- name stdout ----" blocks
    traces = {}
    for m in re.finditer(r"^---- (\S+) stdout ----\n(.*?)(?=^---- \S+ stdout ----|^failures:|^test result|\Z)", text, re.S | re.M):
        traces[m.group(1)] = m.group(2).strip()[:6000]
    binary = "unit"
    for line in text.splitlines():
        if line.strip().startswith("Running unittests"): binary = "unit"
        elif line.strip().startswith("Running tests/"): binary = "integration"
        elif line.strip().startswith("Doc-tests"): binary = "doc"
        m = RUST_TEST.match(line.strip())
        if not m: continue
        name, res = m.group(1), m.group(2)
        status = {"ok": "ok", "FAILED": "fail", "ignored": "skip"}[res]
        if binary == "integration":
            typ, feature = "integration", feature_for_integration(name)
        elif binary == "doc":
            typ, feature = "unit", "Transversal"
        else:
            typ, feature = ("contract" if is_contract("rust", name) else "unit"), feature_for_rust(name)
        add(feature, typ, name, status, "" if status != "fail" else "assertion failed (ver traza)", desc=rust_desc(name), trace=traces.get(name, ""))
    if rc != 0 and not any(r["status"] == "fail" and r["type"] in ("unit", "integration", "contract") for r in records):
        add("Transversal", "static", "cargo test (compilación)", "fail", "\n".join(text.splitlines()[-40:]))

def layer_vitest():
    raw = LAYERS / "vitest.raw.json"
    rc, out, err = sh(f"npx vitest run --reporter=json --outputFile={raw}", timeout=1800)
    data = json.loads(raw.read_text())
    for f in data.get("testResults", []):
        rel = os.path.relpath(f["name"], REPO)
        for a in f.get("assertionResults", []):
            status = {"passed": "ok", "failed": "fail", "skipped": "skip", "pending": "skip", "todo": "skip"}.get(a["status"], a["status"])
            typ = "contract" if is_contract("vitest", rel) else "unit"
            add(feature_for_vitest(rel), typ, f"{rel} › {a['fullName']}", status, "" if status != "fail" else "assertion failed (ver traza)", a.get("duration"), desc=vitest_desc(rel, a["fullName"], a.get("title"), a.get("ancestorTitles")), trace="\n".join(a.get("failureMessages", []))[:6000])
    if rc != 0 and not any(r["status"] == "fail" and r["name"].startswith("src/") for r in records):
        add("Transversal", "static", "vitest (arranque)", "fail", (out + err)[-3000:])

def layer_contract():
    # The CLI's --json envelope is the contract agents script against.
    # cli-demo: the same data dir the sweep and the evals use, so the AI config in the
    # report is the one that was actually exercised (cli-fast would read the real install).
    CLI = "CLI y agentes"
    rc, out, err = sh('make cli-demo ARGS="doctor --json"', timeout=1800)
    body = out[out.find("{"):] if "{" in out else ""
    try:
        d = json.loads(body); okshape = set(d) == {"ok", "data", "error"} and isinstance(d["ok"], bool)
        if okshape and d.get("data"): meta["ai"] = {k: d["data"].get(k) for k in ("provider", "model", "embeddingModel", "aiEnabled")}
        add(CLI, "contract", "emailops-cli doctor --json: envelope {ok,data,error}", "ok" if okshape else "fail", "" if okshape else f"claves: {sorted(d)}", desc="La CLI devuelve siempre el mismo sobre JSON {ok, data, error} para que un agente pueda parsear éxito y fallo con una sola forma", trace=body[:2000] if not okshape else "")
        v = d.get("data") or {}; newest = max(int(f.name[1:].split("__")[0]) for f in (REPO / "src-tauri/migrations").glob("V*__*.sql"))
        good = v.get("schemaVersion") == v.get("latestMigration") == newest and v.get("ok") is True and v.get("warnings") == []
        add(CLI, "contract", "emailops-cli doctor --json: versión de esquema", "ok" if good else "fail", "" if good else f"schemaVersion={v.get('schemaVersion')}, latestMigration={v.get('latestMigration')}, fichero más nuevo V{newest}, ok={v.get('ok')}, avisos={v.get('warnings')}", desc="doctor dice qué migración tiene la BD y cuál trae el binario; en la BD demo recién construida ambas son la última de src-tauri/migrations, y la instalación sale lista y sin avisos")
    except Exception as e:
        add(CLI, "contract", "emailops-cli doctor --json: envelope {ok,data,error}", "fail", f"sin JSON: {e}", trace=(out + err)[-2000:])
        return
    # The binary `make cli-demo` just built, run directly: make would replace the exit code.
    # A worktree build may share another checkout's target dir through CARGO_TARGET_DIR.
    cli = pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or REPO / "src-tauri/target") / "debug/emailops-cli"
    def run_cli(*argv):
        p = subprocess.run([str(cli), *argv], cwd=REPO, capture_output=True, text=True, timeout=300, env=dict(ENV, EMAILOPS_DATA_DIR=str(DEMO_DIR)))
        try: return p.returncode, json.loads(p.stdout), p.stdout + p.stderr
        except Exception: return p.returncode, None, p.stdout + p.stderr
    demo = DEMO_DIR / "emailops.db"
    def db_state(): return subprocess.run(["sqlite3", str(demo), "select count(*), max(version) from refinery_schema_history; select count(*) from emails"], capture_output=True, text=True).stdout
    before = db_state(); rc, d, raw = run_cli("search", "Ollama", "--json")
    good = bool(before.strip()) and rc == 0 and isinstance(d, dict) and d.get("ok") is True and d.get("error") is None and isinstance(d.get("data"), list) and any("Ollama" in (e.get("subject") or "") for e in d["data"]) and db_state() == before
    add(CLI, "contract", "emailops-cli search --json: lectura con sobre ok y código 0", "ok" if good else "fail", "" if good else f"rc={rc}, ok={d.get('ok') if isinstance(d, dict) else None}", desc="Un comando de solo lectura responde con {ok:true, data:[…], error:null} y código 0, encuentra el correo sintético sobre Ollama y no toca el esquema de la BD demo", trace="" if good else raw[-2000:])
    rc, d, raw = run_cli("show", "no-such-id", "--json")
    e = (d or {}).get("error") or {}
    good = rc == 3 and isinstance(d, dict) and d.get("ok") is False and d.get("data") is None and e.get("code") == "not_found" and set(e) == {"code", "params", "message"}
    add(CLI, "contract", "emailops-cli show --json: fallo con sobre de error y código 3", "ok" if good else "fail", "" if good else f"rc={rc}, error={e}", desc="Un id inexistente responde {ok:false, data:null, error:{code:'not_found', params, message}} y sale con código 3, la clase «no encontrado»", trace="" if good else raw[-2000:])

APP = RUN / "app"
V = SKILL / "scripts/verify.sh"
def app_env(): return dict(ENV, VERIFY_RUN_DIR=str(APP))
def reset_ui_prefs():
    """State the sweep needs, seeded in the demo DB before every run.

    `chat_panel_open`: UI state the sweep itself toggles, so a run that dies
    mid-sweep would otherwise change the next run's starting state.

    `lenses_enabled`: on by default, but a run that turned it off (the docs
    check flips it) must not leave the Chat/Formularios steps, which drive the
    Create Lens form, with nothing to open. It is also the gate the
    backend reads (`forms::registry::LENS_CREATE.available`), so with it off the
    chat correctly refuses to route there and those steps would have nothing to
    measure.

    `inbox_active_tab`, `virtual_categories`, a Lens's chart: the sweep creates
    a category and a chart and removes them; a run that dies in between would
    leave the next one on another tab, or with a tab and a chart too many. The same goes for the
    quote it appends to one message and the two threads it marks as unread. No read state may be waiting for a provider."""
    prefs = [("chat_panel_open", "true"), ("lenses_enabled", "true"), ("inbox_active_tab", "all")]
    sql = ";".join(f"INSERT OR REPLACE INTO user_preferences (key, value) VALUES ('{k}', '{v}')" for k, v in prefs)
    sql += ";DELETE FROM user_preferences WHERE key = 'virtual_categories';UPDATE lenses SET chart_json = NULL WHERE name = 'Renewal quotes'"
    sql += ";UPDATE email_bodies SET body = substr(body, 1, instr(body, '<div class=\"gmail_quote\">') - 1) WHERE body LIKE '%VERIFY-QUOTED-HISTORY%'"
    sql += ";UPDATE emails SET read_push_pending_since = NULL;UPDATE emails SET is_read = 1 WHERE sender IN ('Kwame Boateng', 'GlitchTip') AND account_id = 'demo-acct-work'"
    subprocess.run(["sqlite3", str(DEMO_DIR / "emailops.db"), sql], check=True)

def layer_e2e():
    reset_ui_prefs()
    APP.mkdir(exist_ok=True)
    t0 = time.time(); rc, out, err = sh([str(V), "launch"], timeout=1200, env=app_env())
    launch_s = round(time.time() - t0, 1); meta["launch_s"] = launch_s
    (LAYERS / "launch.txt").write_text(out + err)
    if rc != 0:
        add("Transversal", "e2e", "arranque de la instancia de verificación", "fail", (out + err)[-2000:]); return
    rc, out, err = sh(["node", str(SKILL / "scripts/sweep.mjs"), str(APP)], timeout=1800)
    (LAYERS / "sweep.txt").write_text(out + err)
    res = APP / "sweep/results.json"
    if not res.exists():
        add("Transversal", "e2e", "barrida UI (sweep.mjs)", "fail", (out + err)[-2000:]); return
    for r in json.loads(res.read_text()):
        typ = "ui" if re.search(r"barra de herramientas|anchura|cabecera|panel|Escape", r["step"]) else "e2e"
        shots = [str(APP / "sweep" / r["shot"])] if r.get("shot") else []
        add(feature_for_e2e(r["feature"], r["step"]), typ, f"{r['feature']} › {r['step']}", r["status"], r["detail"], None, desc=r.get("expect", ""), expect=r.get("expect", ""), shots=shots, log_tail=log_tail() if r["status"] == "fail" else "")
def log_tail():
    p = APP / "app.log"
    return "\n".join(p.read_text(errors="replace").splitlines()[-25:]) if p.exists() else ""

def layer_oracle():
    rc, out, err = sh(["node", str(SKILL / "scripts/tagboard_check.mjs"), str(APP)], timeout=1800)
    (LAYERS / "tagboard.txt").write_text(out + err)
    res = APP / "tagboard/results.json"
    if not res.exists():
        add("Tag Board y clasificación", "oracle", "oráculo del Tag Board (tagboard_check.mjs)", "fail", (out + err)[-2000:]); return
    for r in json.loads(res.read_text()):
        add("Tag Board y clasificación", "oracle", f"{r['kind']} › {r['step']}", r["status"], r["detail"], None, desc=r.get("expect", ""), expect=r.get("expect", ""), shots=[str(APP / "tagboard" / r["shot"])] if r.get("shot") else [])

def teardown():
    if (APP / "app.pid").exists():
        sh([str(V), "cleanup"], env=app_env())

def layer_evals():
    teardown()  # one llama.cpp at a time on the GPU
    model = os.environ.get("VERIFY_EVAL_MODEL", "")
    judge_model = os.environ.get("VERIFY_JUDGE_MODEL", model)
    flags = "--json --judge" + (f" --model {model}" if model else "") + (f" --judge-model {judge_model}" if judge_model else "")
    meta["evals"] = {"flags": flags, "model": model or "(preferencia ai_model de la BD demo)", "judge_model": judge_model or model or "(preferencia ai_model)"}
    # The judged chat suite can outlast two hours on a laptop GPU; VERIFY_EVAL_TIMEOUT (seconds) raises the cap.
    t0 = time.time(); rc, out, err = sh(f'make cli-eval ARGS="{flags}"', timeout=int(os.environ.get("VERIFY_EVAL_TIMEOUT", "7200")))
    body = out[out.find("{"):] if "{" in out else ""
    (LAYERS / "evals.raw.json").write_text(body or out + err)
    try: d = json.loads(body)
    except Exception:
        add("Chat con el buzón", "eval", "eval de chat (CLI)", "fail", (out + err)[-3000:]); return
    if not d.get("ok"):
        e = d.get("error") or {}
        add("Chat con el buzón", "eval", "eval de chat (CLI)", "fail", f"{e.get('code')}: {e.get('message')}", trace=json.dumps(e, ensure_ascii=False)[:4000]); return
    for c in d["data"]["cases"]:
        failing = [ck for ck in c["checks"] if not ck["passed"]]
        detail = "; ".join(f"{ck['name']}: esperado {ck['expected']!r}, obtenido {ck['actual']!r}" for ck in failing)[:1500]
        model = (c.get("trace") or {}).get("model") or (meta.get("ai") or {}).get("model") or ""
        j = c.get("judge")
        if j and not j.get("passed"):
            sc = j.get("scores") or {}
            detail = (detail + "; " if detail else "") + "juez: " + (sc.get("error") or ", ".join(f"{k} {v:.2f}" for k, v in sc.items() if isinstance(v, (int, float))) + f" < {j.get('threshold')}")
        judge_desc = (f"juez {j['model']} (umbral {j['threshold']}) sobre {', '.join(j['metrics']) or 'sin métricas'}" if j else "sin juez: solo métricas heurísticas")
        add(feature_for_eval(c["id"]), "eval", f"{c['id']} ({c['tier']})", "ok" if c["passed"] else "fail",
            detail or f"{c['checksPassed']}/{c['checksTotal']} checks" + (" · juez ok" if j else ""), c.get("latencyMs"),
            desc=f"Pregunta: {c.get('question', '')} · Checks: {', '.join(ck['name'] for ck in c['checks'])} · {judge_desc}",
            category=c.get("category"), question=c.get("question", ""), answer=c.get("answer", ""), expected_output=c.get("expectedOutput"), ai_trace=c.get("trace"), checks=c["checks"], model=model, judge=judge_desc, judge_report=j)

def _json_run_report(out_dir):
    """Newest JsonRunReport (shared eval schema) in out_dir, or None."""
    files = sorted(f for f in out_dir.glob("*.json") if not f.name.endswith("_metrics.json"))
    return json.loads(files[-1].read_text()) if files else None

def layer_junk():
    # Deterministic junk detector gate: synthetic cases, no model, no DB.
    out = LAYERS / "junk"; out.mkdir(exist_ok=True)
    rc, o, e = sh(f'make eval-junk ARGS="--out {out}"', timeout=1800)
    rep = _json_run_report(out)
    if rep is None:
        add("Correo no deseado", "eval", "junk_eval (harness)", "fail", (o + e)[-3000:]); return
    harness = "junk_eval: casos sintéticos en src-tauri/evals/junk/cases, sin modelo ni BD; cada caso fija el veredicto esperado por eje (spam / phishing / graymail) y las puertas globales limitan la tasa de falsos positivos sobre correo legítimo"
    for it in rep["per_item_results"]:
        add("Correo no deseado", "eval", it["id"], "ok" if it["passed"] else "fail", it.get("detail") or "", None,
            desc=f"Caso sintético de junk_eval; puntuación {it.get('score')}", model="determinista (Naive Bayes local)", judge="sin juez: veredicto esperado por caso", harness=harness, checks=[])
    metrics = sorted(out.glob("*_metrics.json"))
    if metrics:
        m = json.loads(metrics[-1].read_text())
        for g in m.get("gates", []):
            add("Correo no deseado", "eval", f"puerta {g['name']}", "ok" if g["passed"] else "fail",
                f"actual {g['actual']:.4f} · límite {g['limit']:.4f}", None,
                desc="Puerta global del detector sobre el conjunto de casos", model="determinista (Naive Bayes local)", judge="sin juez: umbral fijo", harness=harness, checks=[])

def layer_forms():
    # How the model fills the app's forms (Create Lens is the pilot): synthetic
    # requests, no mailbox data, needs the chat model.
    teardown()
    out = LAYERS / "forms"; out.mkdir(exist_ok=True)
    rc, o, e = sh(f'make eval-forms ARGS="--out {out}"', timeout=3600)
    rep = _json_run_report(out)
    if rep is None:
        add("Chat con el buzón", "eval", "form_fill_eval (harness)", "fail", (o + e)[-3000:]); return
    harness = ("form_fill_eval: peticiones sintéticas en src-tauri/evals/forms/cases.yaml contra la definición "
               "declarativa del formulario (services::forms::registry); cada caso fija qué campos deben quedar "
               "rellenos, cuáles NO debe inventar el modelo, cuántas columnas y con qué tipos, sin juez")
    for it in rep["per_item_results"]:
        add("Chat con el buzón", "eval", it["id"], "ok" if it["passed"] else "fail", it.get("detail") or "", None,
            desc=f"Caso sintético de form_fill_eval; puntuación {it.get('score')}", model=rep.get("model") or "",
            judge="sin juez: comprobaciones por campo", harness=harness, checks=[])

def layer_lenses():
    # What the built-in Lens templates extract: synthetic emails, needs the chat model.
    teardown()
    out = LAYERS / "lenses"; out.mkdir(exist_ok=True)
    model = os.environ.get("VERIFY_EVAL_MODEL", "")
    rc, o, e = sh(f'make eval-lenses ARGS="--out {out}' + (f' --model {model}' if model else '') + '"', timeout=3600)
    rep = _json_run_report(out)
    if rep is None:
        add("Lenses, tareas y adjuntos", "eval", "lens_template_eval (harness)", "fail", (o + e)[-3000:]); return
    harness = ("lens_template_eval: correos sintéticos en src-tauri/evals/lenses/*.yaml, cada uno con la plantilla "
               "integrada que debe leerlo. El correo se inserta en una copia de la BD demo por el mismo camino que la "
               "sincronización (índice FTS incluido); se comprueba que el alcance de la plantilla lo recoge o lo deja "
               "fuera (`scope`) y, con el extractor de producción, el valor de cada columna: texto = debe aparecer "
               "(sin distinguir mayúsculas), vacío = la columna no debe rellenarse. Sin juez")
    for it in rep["per_item_results"]:
        ev = it.get("evidence") or {}  # the email, the extracted row, one check row per column
        add("Lenses, tareas y adjuntos", "eval", it["id"], "ok" if it["passed"] else "fail", it.get("detail") or "", None,
            desc=f"Caso sintético de lens_template_eval; puntuación {it.get('score')}", model=rep.get("model") or model,
            judge="sin juez: comprobaciones por columna y de alcance", harness=harness,
            question=ev.get("input", ""), answer=ev.get("output", ""), checks=ev.get("checks", []))

def layer_translation():
    # Language detection + translation on synthetic cases; needs the chat model.
    teardown()
    out = LAYERS / "translation"; out.mkdir(exist_ok=True)
    model = os.environ.get("VERIFY_EVAL_MODEL", "") or (meta.get("ai") or {}).get("model") or "qwen3.5-4b-q4_k_m"
    cases = REPO / "src-tauri/evals/translation/cases.yaml"
    env = dict(ENV, EMAILOPS_DATA_DIR=str(DEMO_DIR))
    rc, o, e = sh(f'cargo run --manifest-path src-tauri/Cargo.toml --features eval --example translation_eval -- --model {model} --provider llamacpp --cases "{cases}" --out "{out}"', timeout=3600, env=env)
    rep = _json_run_report(out)
    if rep is None:
        add("Redacción y borradores", "eval", "translation_eval (harness)", "fail", (o + e)[-3000:]); return
    harness = "translation_eval: casos sintéticos en src-tauri/evals/translation/cases.yaml; detección de idioma comparada con el código ISO esperado y traducción validada por presencia/ausencia de palabras clave, sin juez"
    for it in rep["per_item_results"]:
        add("Redacción y borradores", "eval", it["id"], "ok" if it["passed"] else "fail", it.get("detail") or "", None,
            desc=f"Caso sintético de translation_eval; puntuación {it.get('score')}", model=rep.get("model") or model, judge="sin juez: heurístico (ISO exacto, palabras clave)", harness=harness, checks=[])

def layer_perf():
    b = MANIFEST["budgets"]
    if "launch_s" in meta:
        add("Transversal", "perf", f"arranque de la instancia de verificación ≤ {b['launch_s']} s", "ok" if meta["launch_s"] <= b["launch_s"] else "fail", f"{meta['launch_s']} s", desc="Tiempo desde `verify.sh launch` hasta que el WebDriver embebido responde; presupuesto en features.json")
    for r in records:
        if r["type"] == "e2e" and "pregunta y respuesta" in r["name"]:
            m = re.search(r"(\d+) s;", r["detail"])
            if m: add("Chat con el buzón", "perf", f"respuesta del chat ≤ {b['chat_answer_s']} s", "ok" if int(m.group(1)) <= b["chat_answer_s"] else "fail", f"{m.group(1)} s")
    ev = [r for r in records if r["type"] == "eval" and r.get("duration_ms")]
    if ev:
        worst = max(ev, key=lambda r: r["duration_ms"])
        add("Chat con el buzón", "perf", f"caso de eval más lento ≤ {b['eval_case_s']} s", "ok" if worst["duration_ms"] / 1000 <= b["eval_case_s"] else "fail", f"{worst['name']}: {worst['duration_ms'] / 1000:.1f} s")

try:
    # Model-backed evals run before the UI layers: a fresh CLI process with the GPU
    # to itself, instead of right after the dev app's teardown (a 35B run after
    # that teardown once degraded to garbage answers at 5x the latency).
    for name, fn in [("git", layer_git), ("static", layer_static), ("rust", layer_rust), ("vitest", layer_vitest), ("contract", layer_contract), ("evals", layer_evals), ("junk", layer_junk), ("forms", layer_forms), ("lenses", layer_lenses), ("translation", layer_translation), ("e2e", layer_e2e), ("oracle", layer_oracle), ("perf", layer_perf)]:
        layer_run(name, fn)
finally:
    teardown()
    sh(["git", "checkout", "--", "src-tauri/gen/schemas"])  # the webdriver dev build rewrites these
    meta["finished"] = datetime.datetime.now().isoformat(timespec="seconds")
    (RUN / "results.json").write_text(json.dumps({"meta": meta, "layers": layers, "records": records, "features": [f["name"] for f in FEATURES] + ["Transversal"], "types": MANIFEST["types"]}, ensure_ascii=False, indent=1))
    counts = {s: sum(r["status"] == s for r in records) for s in ("ok", "fail", "skip", "info")}
    log(f"done: {counts} → {RUN}/results.json")
