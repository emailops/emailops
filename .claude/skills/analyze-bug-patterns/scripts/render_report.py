#!/usr/bin/env python3
"""Render a self-contained interactive HTML report from metrics.json + narrative.json.

Includes a strict privacy guard that rejects any unmasked email address in the
rendered HTML output. Python 3.9+ standard library only.
"""
from __future__ import annotations

import argparse
import html as html_lib
import json
import pathlib
import re
import sys
from typing import Any, Dict, List, Optional, Sequence

EMAIL_RE = re.compile(r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}")

TRIGGER_LABELS: Dict[str, str] = {
    "in_branch_self_or_gate": "In-branch self / gates / review",
    "dedicated_fix_or_other": "Dedicated fix sessions (issues / audits)",
    "dev_manual_testing": "Developer manual testing (live)",
    "dev_screenshot_testing": "Developer screenshot bug reports",
    "verify_emailops_caught": "Caught by e2e verification",
    "adversarial_review": "Caught by adversarial review",
    "user_issue_or_feedback": "External user issue / feedback",
    "ci_failure": "CI / cross-platform failure",
}


def _esc(val: Any) -> str:
    return html_lib.escape(str(val), quote=True)


def _safe_json(obj: Any) -> str:
    return json.dumps(obj).replace("</", "<\\/")


def _priority_class(pri: str) -> str:
    p = pri.strip().upper()
    if p == "P0":
        return "p0"
    if p == "P1":
        return "p1"
    return "p2"


def render_html(
    metrics: Dict[str, Any],
    narrative: Dict[str, Any],
    allow_emails: bool = False,
    private_strings: Sequence[str] = (),
) -> str:
    meta = metrics.get("meta", {})
    git = metrics.get("git", {})
    gs = git.get("summary", {})
    prs = git.get("prs", {})
    wt = git.get("window_tests", {})
    sessions = metrics.get("sessions", {})

    title = narrative.get("title") or f"{meta.get('repo_name', 'Repo')} · Bug & Agent Quality Analysis"
    subtitle = narrative.get("subtitle", "")
    eyebrow = narrative.get("eyebrow", "Engineering Quality & Defect Retrospective")

    # Tiles
    bd = prs.get("window_dedicated_fix_breakdown", {})
    prod_prs = bd.get("product_bug", {}).get("prs", 0)
    prod_fixes = bd.get("product_bug", {}).get("fixes", 0)
    feat_pr_tot = max(prs.get("feat_prs_total", 0), 1)
    feat_pr_pct = round(100.0 * prs.get("feat_prs_with_in_branch_fixes", 0) / feat_pr_tot, 1)

    traced = sessions.get("traced_fix_commits", 0) if sessions.get("available") else 0
    trigs = sessions.get("fix_triggers", {}) if sessions.get("available") else {}
    dev_caught = trigs.get("dev_manual_testing", 0) + trigs.get("dev_screenshot_testing", 0)
    dev_caught_pct = round(100.0 * dev_caught / max(traced, 1), 1) if traced else 0.0

    # Verdict bullets
    verdict_html = "".join(f"<li>{_esc(b)}</li>" for b in narrative.get("verdict_bullets", []))

    # Prioritized improvements
    imp_rows = []
    for imp in narrative.get("improvements", []):
        p = str(imp.get("priority", "P1"))
        imp_rows.append(
            "<tr>"
            f'<td><span class="tag {_priority_class(p)}">{_esc(p)}</span></td>'
            f"<td><strong>{_esc(imp.get('title', ''))}</strong><br>"
            f'<span class="muted">{_esc(imp.get("detail", ""))}</span></td>'
            f"<td>{_esc(imp.get('evidence', ''))}</td>"
            f'<td><span class="tag">{_esc(imp.get("mechanism", ""))}</span></td>'
            f"<td>{_esc(imp.get('effort', ''))}</td>"
            "</tr>"
        )

    # Monthly table rows
    monthly_rows_html = []
    for row in git.get("monthly", []):
        monthly_rows_html.append(
            "<tr>"
            f"<td>{_esc(row['month'])}</td>"
            f'<td class="n">{row["non_merge"]}</td>'
            f'<td class="n">{row["feat"]}</td>'
            f'<td class="n">{row["fix"]}</td>'
            f'<td class="n">{row["fix_pct"]}%</td>'
            f'<td class="n">{row["fix_per_feat"]:.2f}</td>'
            "</tr>"
        )

    # Hotspots table
    hotspot_rows_html = []
    for row in git.get("top_code_hotspots", [])[:12]:
        hotspot_rows_html.append(
            "<tr>"
            f"<td><code>{_esc(row['file'])}</code></td>"
            f'<td class="n">{row["window_fixes"]}</td>'
            f'<td class="n">{row["all_time_fixes"]}</td>'
            "</tr>"
        )

    # Blind spots
    spots_html = []
    for idx, sp in enumerate(narrative.get("blind_spots", []), start=1):
        bullets = "".join(f"<li>{_esc(b)}</li>" for b in sp.get("bullets", []))
        spots_html.append(
            '<div class="spot">'
            f'<h3>{idx}. {_esc(sp.get("title", ""))} <span class="pct">{_esc(sp.get("badge", ""))}</span></h3>'
            f'<p class="muted">{_esc(sp.get("summary", ""))}</p>'
            f"<ul>{bullets}</ul>"
            "</div>"
        )

    # Case studies
    cases_html = []
    for cs in narrative.get("case_studies", []):
        bullets = "".join(f"<li>{_esc(b)}</li>" for b in cs.get("bullets", []))
        cases_html.append(
            '<div class="case">'
            f'<div class="hdr"><span>{_esc(cs.get("title", ""))}</span>'
            f'<span class="tag p0">{_esc(cs.get("badge", ""))}</span></div>'
            f'<div><strong>Context:</strong> {_esc(cs.get("context", ""))}</div>'
            f"<ul>{bullets}</ul>"
            "</div>"
        )

    # Blueprints (optional)
    blueprints_html = []
    for idx, bp in enumerate(narrative.get("blueprints", [])):
        open_attr = " open" if idx == 0 else ""
        items = "".join(f"<li>{_esc(item)}</li>" for item in bp.get("items", []))
        blueprints_html.append(
            f"<details{open_attr}><summary>{_esc(bp.get('title', ''))}</summary>"
            f'<div class="card"><p>{_esc(bp.get("summary", ""))}</p><ol>{items}</ol></div></details>'
        )

    next_steps_html = "".join(f"<li>{_esc(s)}</li>" for s in narrative.get("next_steps", []))
    limits_html = "".join(f"<li>{_esc(s)}</li>" for s in narrative.get("limits", []))

    # Session trigger data for JS chart
    trigger_chart_data: List[List[Any]] = []
    if sessions.get("available") and traced > 0:
        palette = ["--s1", "--s5", "--s2", "--s3", "--s6", "--s4", "--accent", "--axis"]
        for i, (k, v) in enumerate(sorted(trigs.items(), key=lambda kv: -kv[1])):
            trigger_chart_data.append([TRIGGER_LABELS.get(k, k), v, palette[i % len(palette)]])

    monthly_chart_data = git.get("monthly", [])[-9:]
    rc_palette = ["--s2", "--s1", "--s5", "--s6", "--s3", "--s4", "--axis", "--crit"]
    rc_chart_data = [
        [r["name"], r["count"], rc_palette[i % len(rc_palette)]]
        for i, r in enumerate(git.get("window_root_causes", []))
    ]
    win_rc_total = max(sum(r["count"] for r in git.get("window_root_causes", [])), 1)

    session_section = ""
    if sessions.get("available") and trigger_chart_data:
        session_section = f"""
<div class="card chart" id="c-triggers">
  <strong>Heuristic estimate: what preceded fix commits in Claude sessions (N = {traced} traced commits)</strong>
  <svg viewBox="0 0 680 {max(140, len(trigger_chart_data)*34 + 24)}" role="img" aria-label="Session fix triggers"></svg>
  <div class="tip"></div>
</div>
"""

    what_works_html = ""
    if narrative.get("what_works"):
        what_works_html = (
            '<div class="callout-good"><strong>What Already Works:</strong> '
            f'{_esc(narrative["what_works"])}</div>'
        )

    blueprints_section = (
        f"<h2>6. Implementation Blueprints</h2>{''.join(blueprints_html)}"
        if blueprints_html
        else ""
    )

    out = f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{_esc(title)}</title>
<style>
:root{{
  color-scheme:light;
  --page:#f8f9fb;--surface:#ffffff;--surface-2:#f1f4f9;--ink:#16181d;--ink-2:#5c6473;
  --hair:#e4e8ef;--axis:#c5ccd8;--ring:rgba(15,23,42,.10);
  --accent:#2563eb;--accent-soft:#eaf1ff;
  --s1:#2563eb;--s2:#ea580c;--s3:#0d9488;--s4:#d97706;--s5:#7c3aed;--s6:#dc2626;
  --good:#15803d;--good-bg:#ecfdf3;--warn:#b45309;--warn-bg:#fffbeb;
  --crit:#b91c1c;--crit-bg:#fef2f2;--code-bg:#eff3f9;
}}
@media (prefers-color-scheme:dark){{
  :root:where(:not([data-theme="light"])){{
    color-scheme:dark;
    --page:#0c0f14;--surface:#151a22;--surface-2:#1c232e;--ink:#eef2f7;--ink-2:#95a0b3;
    --hair:#27303f;--axis:#3e4a5e;--ring:rgba(255,255,255,.10);
    --accent:#5899ff;--accent-soft:#172740;
    --s1:#5899ff;--s2:#fb923c;--s3:#2dd4bf;--s4:#fbbf24;--s5:#a78bfa;--s6:#f87171;
    --good:#4ade80;--good-bg:rgba(74,222,128,.12);--warn:#fbbf24;--warn-bg:rgba(251,191,36,.12);
    --crit:#f87171;--crit-bg:rgba(248,113,113,.14);--code-bg:#0e131a;
  }}
}}
*{{box-sizing:border-box}}
body{{margin:0;background:var(--page);color:var(--ink);font:15px/1.58 system-ui,-apple-system,"Segoe UI",Inter,sans-serif}}
main{{max-width:1080px;margin:0 auto;padding:34px 24px 88px}}
.eyebrow{{font-size:12px;font-weight:700;text-transform:uppercase;letter-spacing:.08em;color:var(--accent);margin-bottom:6px}}
h1{{font-size:28px;line-height:1.22;letter-spacing:-.02em;margin:0 0 8px}}
h2{{font-size:20px;margin:44px 0 14px;padding-top:16px;border-top:1px solid var(--hair)}}
h3{{font-size:16px;margin:22px 0 8px}}
p{{margin:8px 0}}
.sub{{color:var(--ink-2);margin:0 0 14px}}
.meta-row{{display:flex;flex-wrap:wrap;gap:8px;margin-top:10px}}
.pill{{font-size:12.5px;color:var(--ink-2);background:var(--surface);border:1px solid var(--ring);border-radius:999px;padding:3px 11px}}
code{{font:12.5px/1.4 ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--code-bg);padding:1.5px 5px;border-radius:4px;border:1px solid var(--hair)}}
.card{{background:var(--surface);border:1px solid var(--ring);border-radius:12px;padding:18px 20px;margin:14px 0}}
.verdict{{border-left:4px solid var(--accent)}}
.verdict ul{{margin:8px 0 0;padding-left:20px}}
.verdict li{{margin:7px 0}}
.callout-good{{background:var(--good-bg);border:1px solid var(--ring);border-left:4px solid var(--good);border-radius:10px;padding:13px 16px;margin:14px 0;font-size:14px}}
.tiles{{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:12px;margin:18px 0}}
.tile{{background:var(--surface);border:1px solid var(--ring);border-radius:12px;padding:14px 16px}}
.tile .v{{font-size:26px;font-weight:700;line-height:1.1}}
.tile .v.crit{{color:var(--crit)}}.tile .v.good{{color:var(--good)}}.tile .v.accent{{color:var(--accent)}}
.tile .l{{color:var(--ink-2);font-size:12.5px;margin-top:5px;line-height:1.35}}
table{{border-collapse:collapse;width:100%;font-size:13.8px}}
th,td{{text-align:left;vertical-align:top;padding:9px 10px;border-bottom:1px solid var(--hair)}}
th{{color:var(--ink-2);font-weight:600;font-size:12.5px;text-transform:uppercase;letter-spacing:.03em}}
tr:last-child td{{border-bottom:none}}
td.n,th.n{{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}}
.tag{{display:inline-block;font-size:11.5px;font-weight:600;padding:2px 8px;border-radius:999px;border:1px solid var(--ring);color:var(--ink-2);white-space:nowrap}}
.tag.p0{{background:var(--crit-bg);color:var(--crit);border-color:transparent}}
.tag.p1{{background:var(--warn-bg);color:var(--warn);border-color:transparent}}
.tag.p2{{background:var(--accent-soft);color:var(--accent);border-color:transparent}}
.muted{{color:var(--ink-2);font-size:13.5px}}
.grid-2{{display:grid;grid-template-columns:repeat(auto-fit,minmax(320px,1fr));gap:14px;margin:14px 0}}
.spot{{background:var(--surface);border:1px solid var(--ring);border-radius:12px;padding:16px 18px}}
.spot h3{{margin:0 0 6px;display:flex;align-items:center;justify-content:space-between;gap:8px}}
.spot .pct{{font-size:13px;font-weight:700;color:var(--accent);white-space:nowrap}}
.spot ul{{margin:8px 0 0;padding-left:18px;font-size:13.8px}}
.spot li{{margin:5px 0}}
.case-grid{{display:grid;grid-template-columns:repeat(auto-fit,minmax(290px,1fr));gap:12px;margin:12px 0}}
.case{{background:var(--surface-2);border:1px solid var(--hair);border-radius:10px;padding:13px 15px;font-size:13.5px}}
.case .hdr{{font-weight:700;margin-bottom:6px;display:flex;justify-content:space-between;gap:8px}}
.case ul{{margin:6px 0 0;padding-left:18px}}
.chart{{position:relative}}
.chart svg{{display:block;width:100%;height:auto;overflow:visible}}
.chart text{{fill:var(--ink-2);font:12px system-ui,-apple-system,"Segoe UI",sans-serif}}
.chart .val{{fill:var(--ink);font-weight:600}}
.legend{{display:flex;gap:16px;flex-wrap:wrap;font-size:12.5px;color:var(--ink-2);margin:6px 0 10px}}
.legend i{{display:inline-block;width:10px;height:10px;border-radius:3px;margin-right:6px;vertical-align:-1px}}
.tip{{position:absolute;pointer-events:none;background:var(--surface);color:var(--ink);border:1px solid var(--ring);box-shadow:0 6px 18px rgba(0,0,0,.16);border-radius:8px;padding:7px 10px;font-size:12.5px;white-space:nowrap;opacity:0;transition:opacity .08s;z-index:20}}
.hit{{fill:transparent;cursor:default}}
details{{margin:10px 0}}
summary{{cursor:pointer;color:var(--accent);font-weight:600;font-size:13.8px}}
ol.opts li{{margin:8px 0}}
</style>
</head>
<body>
<main>
<header>
  <div class="eyebrow">{_esc(eyebrow)}</div>
  <h1>{_esc(title)}</h1>
  <p class="sub">{_esc(subtitle)}</p>
  <div class="meta-row">
    <span class="pill">Window: {_esc(meta.get('date_first', ''))} → {_esc(meta.get('date_last', ''))} (focus ≥ {_esc(meta.get('window_since', ''))})</span>
    <span class="pill">HEAD: <code>{_esc(meta.get('head', ''))}</code></span>
    <span class="pill">Commits: {gs.get('total_commits', 0)} · PRs: {prs.get('total_merged_prs', 0)}</span>
    <span class="pill">Sessions: {sessions.get('window_sessions', 0) if sessions.get('available') else 'n/a'}</span>
  </div>
</header>

<div class="card verdict">
  <strong>Executive Verdict</strong>
  <ul>{verdict_html}</ul>
</div>

<div class="tiles">
  <div class="tile"><div class="v crit">{gs.get('fix_pct', 0)}%</div><div class="l">non-merge commits are fixes ({gs.get('fix_commits', 0)} / {gs.get('non_merge_commits', 0)}; {gs.get('fix_per_feat', 0)} per feat)</div></div>
  <div class="tile"><div class="v crit">{feat_pr_pct}%</div><div class="l">of Feature PRs needed in-branch fixes ({prs.get('feat_prs_with_in_branch_fixes', 0)} / {prs.get('feat_prs_total', 0)})</div></div>
  <div class="tile"><div class="v accent">{prod_prs} PRs</div><div class="l">escaped product-bug PRs in focus window ({prod_fixes} fixes)</div></div>
  <div class="tile"><div class="v good">{wt.get('pct_with_test', 0)}%</div><div class="l">of window fix commits include a regression test ({wt.get('with_test', 0)} / {wt.get('with_test', 0) + wt.get('no_test', 0)})</div></div>
  <div class="tile"><div class="v">{dev_caught_pct}%</div><div class="l">of traced session fixes caught only via live manual / screenshot testing</div></div>
</div>

<h2>1. Prioritized Improvements</h2>
<div class="card" style="padding:6px 8px">
<table>
<thead><tr><th>Pri</th><th>Improvement</th><th>Evidence</th><th>Mechanism</th><th>Effort</th></tr></thead>
<tbody>{''.join(imp_rows)}</tbody>
</table>
</div>

<h2>2. Defect Trend Over Time</h2>
<div class="card chart" id="c-monthly">
  <strong>Monthly non-merge commits: feat vs. fix/revert vs. other</strong>
  <div class="legend">
    <span><i style="background:var(--s1)"></i>feat</span>
    <span><i style="background:var(--s6)"></i>fix / revert</span>
    <span><i style="background:var(--axis)"></i>other</span>
  </div>
  <svg viewBox="0 0 700 230" role="img" aria-label="Monthly commits"></svg>
  <div class="tip"></div>
  <details><summary>Show monthly table</summary>
    <table>
      <thead><tr><th>Month</th><th class="n">Non-merge</th><th class="n">feat</th><th class="n">fix</th><th class="n">fix %</th><th class="n">fix / feat</th></tr></thead>
      <tbody>{''.join(monthly_rows_html)}</tbody>
    </table>
  </details>
</div>

<h2>3. Root Causes &amp; Code Hotspots (Focus Window)</h2>
<div class="grid-2">
  <div class="card chart" id="c-rc">
    <strong>Heuristic root-cause buckets (N = {win_rc_total} window fixes; keyword estimate)</strong>
    <svg viewBox="0 0 460 {max(180, len(rc_chart_data)*32 + 20)}" role="img" aria-label="Root causes"></svg>
    <div class="tip"></div>
  </div>
  <div class="card" style="padding:12px 14px">
    <strong style="display:block;margin-bottom:8px">Top Code Hotspots</strong>
    <table>
      <thead><tr><th>File</th><th class="n">Window</th><th class="n">All-time</th></tr></thead>
      <tbody>{''.join(hotspot_rows_html)}</tbody>
    </table>
  </div>
</div>

<h2>4. Structural Blind Spots</h2>
<div class="grid-2">{''.join(spots_html)}</div>

<h2>5. Session Evidence &amp; Case Studies</h2>
{session_section}
<div class="case-grid">{''.join(cases_html)}</div>
{what_works_html}

{blueprints_section}

<h2>7. Suggested Next Steps</h2>
<div class="card"><ol class="opts">{next_steps_html}</ol></div>

<h2>8. Methodology &amp; Limits</h2>
<ul class="muted">{limits_html}</ul>
</main>
<script>
(function(){{
  const css = n => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
  const NS = 'http://www.w3.org/2000/svg';
  function el(tag, attrs, parent){{
    const e = document.createElementNS(NS, tag);
    for (const k in attrs) e.setAttribute(k, attrs[k]);
    if (parent) parent.appendChild(e);
    return e;
  }}
  function tipFor(root){{
    const tip = root.querySelector('.tip');
    return {{
      show(html, evt){{
        tip.innerHTML = html; tip.style.opacity = 1;
        const r = root.getBoundingClientRect();
        let x = evt.clientX - r.left + 12, y = evt.clientY - r.top - 44;
        if (x + tip.offsetWidth > r.width) x = Math.max(4, r.width - tip.offsetWidth - 6);
        if (y < 4) y = evt.clientY - r.top + 16;
        tip.style.left = x + 'px'; tip.style.top = y + 'px';
      }},
      hide(){{ tip.style.opacity = 0; }}
    }};
  }}

  const monthly = {_safe_json(monthly_chart_data)};
  if (monthly.length) {{
    const root = document.getElementById('c-monthly'), svg = root.querySelector('svg'), tip = tipFor(root);
    const L = 40, R = 680, top = 16, H = 175;
    const maxV = Math.max(10, ...monthly.map(d => d.non_merge)) * 1.15;
    const step = (R - L) / monthly.length, colW = Math.min(48, step * 0.65);
    const y = v => top + H - (v / maxV) * H;
    [0, 0.25, 0.5, 0.75, 1].forEach(f => {{
      const t = Math.round(maxV * f);
      el('line', {{x1:L, x2:R, y1:y(t), y2:y(t), stroke: f ? css('--hair') : css('--axis'), 'stroke-width':1}}, svg);
      const tx = el('text', {{x:L-8, y:y(t)+4, 'text-anchor':'end'}}, svg);
      tx.textContent = t;
    }});
    monthly.forEach((d, i) => {{
      const cx = L + i * step + (step - colW) / 2;
      let acc = 0;
      [['feat','--s1',d.feat], ['fix','--s6',d.fix], ['other','--axis',d.other]].forEach((s, k) => {{
        if (!s[2]) return;
        const y0 = y(acc), y1 = y(acc + s[2]), h = Math.max(y0 - y1 - (k===2?0:1), 1);
        el('rect', {{x:cx, y:y1, width:colW, height:h, rx:k===2?3:0, fill:css(s[1])}}, svg);
        acc += s[2];
      }});
      const lbl = el('text', {{x:cx+colW/2, y:y(d.non_merge)-6, 'text-anchor':'middle', class:'val'}}, svg);
      lbl.textContent = d.fix_pct + '%';
      const xm = el('text', {{x:cx+colW/2, y:top+H+18, 'text-anchor':'middle'}}, svg);
      xm.textContent = d.month;
      const hit = el('rect', {{x:L+i*step, y:top, width:step, height:H, class:'hit'}}, svg);
      hit.addEventListener('mousemove', e => tip.show(
        `<b>${{d.month}}</b> (${{d.non_merge}} commits)<br>feat: <b>${{d.feat}}</b> · fix: <b>${{d.fix}}</b> (${{d.fix_pct}}%) · other: ${{d.other}}`, e
      ));
      hit.addEventListener('mouseleave', tip.hide);
    }});
  }}

  function drawHBar(id, rows, total, L, R, W) {{
    const root = document.getElementById(id);
    if (!root || !rows.length) return;
    const svg = root.querySelector('svg'), tip = tipFor(root);
    const top = 8, bh = 22, gap = 10;
    const maxV = Math.max(1, ...rows.map(r => r[1])) * 1.12;
    const x = v => L + (v / maxV) * (R - L);
    rows.forEach((d, i) => {{
      const y = top + i * (bh + gap), w = Math.max(x(d[1]) - L, 4);
      const pct = (100 * d[1] / Math.max(total, 1)).toFixed(1);
      const lab = el('text', {{x:L-8, y:y+bh/2+4, 'text-anchor':'end'}}, svg);
      lab.textContent = d[0];
      el('rect', {{x:L, y:y, width:w, height:bh, rx:4, fill:css(d[2])}}, svg);
      const val = el('text', {{x:L+w+7, y:y+bh/2+4, class:'val'}}, svg);
      val.textContent = `${{d[1]}} (${{pct}}%)`;
      const hit = el('rect', {{x:0, y:y-gap/2, width:W, height:bh+gap, class:'hit'}}, svg);
      hit.addEventListener('mousemove', e => tip.show(`<b>${{d[0]}}</b><br>${{d[1]}} of ${{total}} (${{pct}}%)`, e));
      hit.addEventListener('mouseleave', tip.hide);
    }});
  }}

  drawHBar('c-rc', {_safe_json(rc_chart_data)}, {win_rc_total}, 192, 395, 455);
  drawHBar('c-triggers', {_safe_json(trigger_chart_data)}, {max(traced, 1)}, 265, 590, 675);
}})();
</script>
</body>
</html>
"""

    if not allow_emails:
        leaks = EMAIL_RE.findall(out)
        if leaks:
            raise ValueError(f"Privacy guard blocked unmasked email address(es) in report output ({len(leaks)} found)")
    out_lower = out.lower()
    for secret in private_strings:
        if secret and secret.lower() in out_lower:
            raise ValueError("Privacy guard blocked a clone-local private string in report output")
    return out


def _load_repo_private_strings(repo_path: Optional[str]) -> List[str]:
    if not repo_path:
        return []
    import subprocess

    try:
        common = subprocess.run(
            ["git", "-C", repo_path, "rev-parse", "--path-format=absolute", "--git-common-dir"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    except subprocess.CalledProcessError:
        return []
    pfile = pathlib.Path(common) / "info" / "private-strings"
    if not pfile.is_file():
        return []
    return [
        line.strip()
        for line in pfile.read_text(encoding="utf-8", errors="replace").splitlines()
        if line.strip() and not line.strip().startswith("#")
    ]


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Render interactive bug-analysis HTML report.")
    parser.add_argument("--metrics", required=True, help="Path to metrics.json from collect_metrics.py")
    parser.add_argument("--narrative", required=True, help="Path to narrative.json authored by the agent")
    parser.add_argument("--out", required=True, help="Output HTML file path")
    parser.add_argument("--repo", default=".", help="Git repo path for loading .git/info/private-strings")
    parser.add_argument("--allow-synthetic-emails", action="store_true", help="Disable strict zero-email guard")
    args = parser.parse_args(argv)

    metrics = json.loads(pathlib.Path(args.metrics).read_text(encoding="utf-8"))
    narrative = json.loads(pathlib.Path(args.narrative).read_text(encoding="utf-8"))
    private_strings = _load_repo_private_strings(args.repo)
    rendered = render_html(
        metrics,
        narrative,
        allow_emails=args.allow_synthetic_emails,
        private_strings=private_strings,
    )

    out_path = pathlib.Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(rendered, encoding="utf-8")
    print(f"Wrote report to {out_path} ({len(rendered)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
