#!/bin/bash
# Enforces the hexagonal dependency rules of TRD §1 on the Cargo graph:
#   domain          → std only
#   application     → domain (+ serde)
#   contract        → serde + ts-rs only (IPC DTOs)
#   infrastructure  → application, domain, adapters
#   latex-editor    → everything (composition root)
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
deps() { cargo tree -p "$1" --edges normal --prefix none --format '{p}' | awk '{print $1}' | sort -u; }

domain=$(deps domain | grep -vx domain || true)
if [ -n "$domain" ]; then echo "domain must have no dependencies, found: $domain"; fail=1; fi

app=$(deps application | grep -Ex 'tauri.*|tokio.*|infrastructure|rusqlite.*|cap-std.*|wry|tao' || true)
if [ -n "$app" ]; then echo "application must not depend on frameworks/adapters, found: $app"; fail=1; fi

contract=$(deps contract | grep -Ex 'tauri.*|tokio.*|domain|application|infrastructure|wry|tao' || true)
if [ -n "$contract" ]; then echo "contract must be plain data (serde + ts-rs), found: $contract"; fail=1; fi

infra=$(deps infrastructure | grep -Ex 'tauri.*|wry|tao' || true)
if [ -n "$infra" ]; then echo "infrastructure must not depend on Tauri, found: $infra"; fail=1; fi

# The shadcn CLI (4.23) has resolved our utils alias to an unrelated npm package named `cn` twice.
if grep -q '"cn"' app/package.json || grep -rq 'from "cn"' app/src; then echo "unexpected npm package \`cn\` (shadcn alias bug): use @/shared/lib/utils"; fail=1; fi

[ $fail -eq 0 ] && echo "layers ok"
exit $fail
