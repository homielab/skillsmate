#!/usr/bin/env python3
"""Regenerate crates/skills-core/src/agents/table.rs from the upstream CLI.

Usage: python3 tools/gen_agents.py <skills-repo>/src/agents/definitions.ts <commit> \
    > crates/skills-core/src/agents/table.rs

Plain paths and common `existsSync(...)` / `join(...)` forms are translated
automatically. Detection rules that call a helper are listed in SPECIAL; the
script stops on anything it doesn't recognise, so review new upstream agents
by hand when it does.
"""
import re
import sys

src = open(sys.argv[1]).read()
commit = sys.argv[2]
body = src[src.index('const AGENT_SPECS'):]
body = body[:body.index('\n};\n')]

# Helpers that return an agent's home folder (see `Root` in agents/mod.rs).
ROOTS = {'getQwenHome': 'Qwen', 'getHermesHome': 'Hermes', 'getReasonixHome': 'Reasonix'}

SPECIAL_DETECT = {
    'astrbot': ['EnvSet("ASTRBOT_ROOT")', 'Home(".astrbot")', 'Project("astrbot")', 'Project("data/plugins")'],
    'openclaw': ['Root(Root::OpenClaw)'],
    'eve': ['EveProject'],
    'kimchi': ['Home(".config/kimchi")'],
    'minimax-code': ['Home(".minimax")', 'Absolute("/Applications/MiniMax Code.app")'],
    'posit-assistant': ['Home(".posit/assistant")', 'Home(".positai")'],
    'zed': ['Config("zed")', 'EnvJoin { var: "APPDATA", rel: "Zed" }',
            'EnvJoin { var: "FLATPAK_XDG_CONFIG_HOME", rel: "zed" }'],
    'zcode': ['Home(".zcode")', 'Absolute("/Applications/ZCode.app")'],
    'universal': [],
}
SPECIAL_GLOBAL = {
    'openclaw': 'GlobalDir::Root(Root::OpenClaw)',
}


def strip_comments(text):
    text = re.sub(r'^\s*//.*\n', '', text, flags=re.M)
    return re.sub(r'(,|\{|\(|=>)\s*//[^\n]*', r'\1', text)


def field(block, name):
    m = re.search(r'^    ' + name + r':\s*(.*?)(?=,\n    \w+:|,?\Z)', block, re.S | re.M)
    return re.sub(r'\s+', ' ', m.group(1)).strip() if m else None


def die(key, what, text):
    sys.exit(f'gen_agents: {key}: unrecognised {what}: {text}')


def path_expr(key, expr):
    """A resolver body such as `join(configHome, 'x')`, as a GlobalDir."""
    expr = re.sub(r'^\(\{[^}]*\}\) => ', '', expr.strip())
    if re.fullmatch(r"'[^']*'", expr):
        return f'GlobalDir::Home("{expr[1:-1]}")'
    m = re.fullmatch(r"join\((home|configHome), '([^']*)'\)", expr)
    if m:
        kind = 'Home' if m.group(1) == 'home' else 'Config'
        return f'GlobalDir::{kind}("{m.group(2)}")'
    m = re.fullmatch(r"join\(envHome\('(\w+)', '([^']*)', home\), '([^']*)'\)", expr)
    if m:
        return f'GlobalDir::EnvHome {{ var: "{m.group(1)}", fallback: "{m.group(2)}", rel: "{m.group(3)}" }}'
    m = re.fullmatch(r"join\((\w+)\(home\), 'skills'\)", expr)
    if m and m.group(1) in ROOTS:
        return f'GlobalDir::Root(Root::{ROOTS[m.group(1)]})'
    die(key, 'path', expr)


def global_dir(key, value):
    if value is None or value == 'undefined':
        return 'None'
    if key in SPECIAL_GLOBAL:
        return f'Some({SPECIAL_GLOBAL[key]})'
    return f'Some({path_expr(key, value)})'


def legacy_dirs(key, value):
    if value is None:
        return '&[]'
    inner = value.strip()[1:-1].strip().rstrip(',')
    items = re.findall(r"\(\{[^}]*\}\) => (?:join\((?:[^()]|\([^()]*\))*\))|'[^']*'", inner)
    return '&[' + ', '.join(path_expr(key, i) for i in items) + ']'


def legacy_project_dirs(value):
    dirs = [d for d in re.findall(r"'([^']*)'", value or '') if d != 'skills']
    return '&[' + ', '.join(f'"{d}"' for d in dirs) + ']'


def detect_term(key, term):
    term = term.strip()
    m = re.fullmatch(r"existsSync\(join\((home|configHome|cwd), '([^']*)'\)\)", term)
    if m:
        kind = {'home': 'Home', 'configHome': 'Config', 'cwd': 'Project'}[m.group(1)]
        return f'{kind}("{m.group(2)}")'
    m = re.fullmatch(r"existsSync\(envHome\('(\w+)', '([^']*)', home\)\)", term)
    if m:
        return f'EnvHome {{ var: "{m.group(1)}", fallback: "{m.group(2)}" }}'
    m = re.fullmatch(r"existsSync\((\w+)\(home\)\)", term)
    if m and m.group(1) in ROOTS:
        return f'Root(Root::{ROOTS[m.group(1)]})'
    m = re.fullmatch(r"existsSync\('(/[^']*)'\)", term)
    if m:
        return f'Absolute("{m.group(1)}")'
    die(key, 'detection', term)


def detect(key, value):
    if key in SPECIAL_DETECT:
        return SPECIAL_DETECT[key]
    if re.fullmatch(r"'[^']*'", value):
        return [f'Home("{value[1:-1]}")']
    expr = re.sub(r'^\(\{[^}]*\}\) => ', '', value)
    return [detect_term(key, t) for t in expr.split('||')]


rows = []
for m in re.finditer(r"\n  '?([a-z0-9-]+)'?: \{\n(.*?)\n  \},", body, re.S):
    key, block = m.group(1), strip_comments(m.group(2))
    display = re.search(r"displayName: '([^']*)'", block).group(1)
    project = re.search(r"skillsDir: '([^']*)'", block).group(1)
    markers = ', '.join('Marker::' + x for x in detect(key, field(block, 'detect')))
    rows.append(f'''    AgentDef {{
        id: "{key}",
        display_name: "{display}",
        project_dir: "{project}",
        global_dir: {global_dir(key, field(block, 'globalSkillsDir'))},
        legacy_project_dirs: {legacy_project_dirs(field(block, 'legacySkillsDirs'))},
        legacy_global_dirs: {legacy_dirs(key, field(block, 'legacyGlobalSkillsDirs'))},
        global_reads_canonical: {str(field(block, 'globalReadsCanonical') != 'false').lower()},
        detect: &[{markers}],
        hidden_from_universal_list: {str(field(block, 'showInUniversalList') == 'false').lower()},
        create_project_dir_by_default: {str(field(block, 'createProjectSkillsDirByDefault') == 'true').lower()},
    }},''')

print(f'''//! Agent registry, generated from `src/agents/definitions.ts` in
//! vercel-labs/skills at commit `{commit}`. Regenerate with
//! `tools/gen_agents.py` when upstream adds or changes agents; do not
//! hand-edit entries.

use super::{{AgentDef, GlobalDir, Marker, Root}};

pub(super) static AGENTS: &[AgentDef] = &[
{chr(10).join(rows)}
];''')
