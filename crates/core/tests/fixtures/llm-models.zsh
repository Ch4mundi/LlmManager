#!/bin/zsh
# Gemeinsame Modell-Registry für den lokalen llama.cpp-Server.
# Wird von llama-serve (Start), llm-start/llm-stop/llm-status (Auswahl/Status)
# gesourct. Ein Eintrag pro Modell-Key.
#
#   LLM_GGUF   – Pfad zur GGUF-Datei
#   LLM_ALIAS  – --alias (Modell-ID der OpenAI-API)
#   LLM_CTX    – Kontextlänge (-c)
#   LLM_EXTRA  – zusätzliche llama-server-Flags (z. B. MTP-Spekulativdecoding)
#   LLM_DESC   – Kurzbeschreibung fürs Menü

typeset -gA LLM_GGUF LLM_ALIAS LLM_CTX LLM_EXTRA LLM_DESC

# --- qwen3.6-35B-A3B (MoE, 3B aktiv) — schneller Daily Driver, Default ---
LLM_GGUF[qwen3.6]="$HOME/.lmstudio/models/unsloth/Qwen3.6-35B-A3B-GGUF/Qwen3.6-35B-A3B-UD-IQ4_XS.gguf"
LLM_ALIAS[qwen3.6]="qwen3.6-35b-a3b"
LLM_CTX[qwen3.6]=65536
LLM_EXTRA[qwen3.6]=""
LLM_DESC[qwen3.6]="35B-A3B MoE · 3B aktiv · 64K ctx · ~19 GB · schnell (Default)"

# --- qwen3.5-9B (dense, klein) — schnell & speicherleicht, für hermes ---
# Aktuelles 2026er-Qwen, nur ~5,2 GB → ~15 GB frei (kein Swap-/Thermik-Druck).
# f16-KV-Cache (kein --cache-type, Speicher reicht locker); -fa on. 256K nativ,
# hier 64K (hermes-Min.). Gemessen: ~21 tok/s gen, 514 tok/s prompt, Tool-Calling ok.
# (Der "cache_reuse not supported"-Hinweis kommt von -fa; Basis-Prefix-Cache läuft trotzdem.)
LLM_GGUF[qwen3.5]="$HOME/.lmstudio/models/lmstudio-community/Qwen3.5-9B-GGUF/Qwen3.5-9B-Q4_K_M.gguf"
LLM_ALIAS[qwen3.5]="qwen3.5-9b"
LLM_CTX[qwen3.5]=65536
LLM_EXTRA[qwen3.5]="-fa on"
LLM_DESC[qwen3.5]="9B dense · 64K ctx · ~5 GB · sehr schnell · für hermes"

# --- qwen3.8-27B (dense), optimiert für hermes (Multi-Turn) ---
# Dense-Modell: schwerer als das MoE oben, dafür höhere Qualität.
# KEIN MTP: Spekulativdecoding beschleunigt zwar Einzel-Generierung, deaktiviert
# aber den Prefix-Cache (`cache_reuse`). Für einen Agenten wie hermes ist der
# Prefix-Cache wichtiger — sonst wird bei jedem Turn der ganze (wachsende)
# Kontext neu verarbeitet. Daher hier: cache_reuse aktiv (aus den Common-Flags),
# Flash-Attention erzwungen, q8_0-KV-Cache fürs Speicherbudget (24 GB).
# MTP-Variante (Einzel-Prompt-Durchsatz) siehe Key qwen3.8-mtp.
_Q38_DIR="$HOME/.lmstudio/models/unsloth/Qwen3.8-27B-GGUF"
LLM_GGUF[qwen3.8]="$_Q38_DIR/Qwen3.8-27B-UD-IQ4_XS.gguf"
LLM_ALIAS[qwen3.8]="qwen3.8-27b"
# 64K: hermes verlangt min. 64K Kontext. Dank GQA ist der KV-Cache klein
# (bei 32K nur ~1,2 GB über dem Modell), 64K q8 passt noch unter das 20-GB-Limit.
LLM_CTX[qwen3.8]=65536
LLM_EXTRA[qwen3.8]="-fa on --cache-type-k q8_0 --cache-type-v q8_0"
LLM_DESC[qwen3.8]="27B dense · 64K ctx · Prefix-Cache+FA · für hermes"

# --- qwen3.8-27B mit MTP-Spekulativdecoding (Einzel-Prompt-Durchsatz) ---
# Schneller bei EINER langen Generierung, aber ohne Prefix-Cache (langsamer im
# Multi-Turn). Zum Vergleichen/Benchmarken.
LLM_GGUF[qwen3.8-mtp]="$_Q38_DIR/Qwen3.8-27B-UD-IQ4_XS.gguf"
LLM_ALIAS[qwen3.8-mtp]="qwen3.8-27b"
LLM_CTX[qwen3.8-mtp]=65536
LLM_EXTRA[qwen3.8-mtp]="--spec-type draft-mtp -md $_Q38_DIR/MTP/mtp-Qwen3.8-27B-Q4_0.gguf --spec-draft-n-max 3 --cache-type-k q8_0 --cache-type-v q8_0"
LLM_DESC[qwen3.8-mtp]="27B dense + MTP · 32K ctx · Einzel-Prompt schneller, kein Prefix-Cache"

# --- qwen4-35B-A3B (MoE, 3B aktiv) — Nachfolger von qwen3.6, stark bei Agenten/Tools ---
# Zwei Dateien im selben Ordner: 17,2 GB Hauptmodell + 11,5 GB N-Gram-Tabelle (Engram).
# Die Tabelle bleibt auf der SSD und wird bei Bedarf gelesen (--lazy-mode auto, Default).
# NICHT Unsloths Flag "-ot per_layer_token_embd=CPU" übernehmen: schaltet --fit ab und
# führte auf einem 24-GB-Mac zu Metal "Insufficient Memory".
# --cache-ram 1024: Default wären bis zu 8 GB RAM für alte Prompts, zu viel für 24 GB.
# Braucht llama.cpp >= 1.2.0 (Build 9960 kann qwen4 nicht laden).
LLM_GGUF[qwen4]="$HOME/.lmstudio/models/unsloth/Qwen4-35B-A3B-GGUF/Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf"
LLM_ALIAS[qwen4]="qwen4-35b-a3b"
LLM_CTX[qwen4]=65536
LLM_EXTRA[qwen4]="--cache-ram 1024 --temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.0"
LLM_DESC[qwen4]="35B-A3B MoE · 3B aktiv · 64K ctx · ~19 GB + 11,5 GB SSD · für hermes"

# Reihenfolge fürs Menü (assoziative Arrays sind unsortiert)
typeset -ga LLM_ORDER=(qwen3.5 qwen3.6 qwen4 qwen3.8 qwen3.8-mtp)

LLM_DEFAULT_KEY=qwen3.6
LLM_STATE_FILE="$HOME/.config/llm-serve/selected"
