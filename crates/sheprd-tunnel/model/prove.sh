#!/usr/bin/env bash
# Proves lemmas of the tunnel v2 model one at a time, each with a timeout,
# and compares each result with the one recorded in expected.txt.
#
#   ./prove.sh [-n] [-t SECONDS] [-j JOBS] [-H HEURISTIC] [-o DIR] FLAGS [LEMMA...]
#
# FLAGS is a comma-separated list of the theory's flags (SESSION, PAIRING, V1,
# RECHECK, STOREPIN, UNIQUEPIN, EXACTHASH). With no LEMMA, every lemma of
# that configuration is tried, except those expected.txt marks "skip". One
# line per lemma is printed:
#
#   STATUS   RESULT   NAME   (steps)   seconds
#
# RESULT is what the prover said: verified, falsified, timeout or error. On
# an exists-trace lemma "verified" means a trace was found and "falsified"
# that none exists. STATUS is:
#
#   ok          the result is the recorded one
#   CHANGED     it is not: the model or the prover changed, or the limit is
#               too short
#   unrecorded  a lemma marked "skip" was named and tried: no result is
#               recorded to compare with
#   skipped     not tried; the reason follows
#
# The exit status is 0 when no lemma is CHANGED or in error. That says the
# model still gives the recorded results, findings included; it does not say
# every claim of the spec holds. README.md has the results and the findings.
#
# With -n nothing is proven: the lemmas that would be tried are listed with
# the result expected of each, and the skipped ones with the reason.
#
# Full prover output goes to DIR (default: a new temporary directory; a
# relative DIR is relative to this folder), one log per lemma. SECONDS
# defaults to 900 and JOBS to 4; each prover gets four threads. HEURISTIC is
# Tamarin's --heuristic. It replaces the tactic each lemma names for itself,
# so leave it out unless you are experimenting.
#
# Needs tamarin-prover and GNU timeout (Homebrew: coreutils) on the PATH.
set -euo pipefail

timeout_s=900
jobs=4
heuristic=""
out=""
dry_run=0
while getopts "nt:j:H:o:" opt; do
  case "$opt" in
    n) dry_run=1 ;;
    t) timeout_s=$OPTARG ;;
    j) jobs=$OPTARG ;;
    H) heuristic=$OPTARG ;;
    o) out=$OPTARG ;;
    *) exit 2 ;;
  esac
done
shift $((OPTIND - 1))
if (($# < 1)); then
  sed -n '2,38p' "$0" >&2
  exit 2
fi

flags=$1
shift
cd "$(dirname "$0")"
if ((!dry_run)); then
  tmp=${TMPDIR:-/tmp}
  out=${out:-$(mktemp -d "${tmp%/}/tunnel-v2-model.XXXXXX")}
  mkdir -p "$out"
fi

options=(--derivcheck-timeout=0)
IFS=',' read -r -a flag_list <<<"$flags"
for flag in "${flag_list[@]}"; do
  options+=("-D=$flag")
done
if [[ -n "$heuristic" ]]; then
  options+=("--heuristic=$heuristic")
fi

# has_flag NAME: whether the flag is among FLAGS.
has_flag() {
  local flag
  for flag in "${flag_list[@]}"; do
    [[ "$flag" == "$1" ]] && return 0
  done
  return 1
}

# expectation LEMMA: sets "expected" (verified, falsified or skip) and "why"
# from the first line of expected.txt that matches this configuration.
expectation() {
  local when pattern result rest term matches
  expected=verified
  why=""
  while read -r when pattern result rest; do
    [[ -z "$when" || "$when" == \#* ]] && continue
    # The pattern is a shell pattern on purpose.
    # shellcheck disable=SC2053
    [[ "$1" == $pattern ]] || continue
    matches=1
    if [[ "$when" != "*" ]]; then
      IFS=',' read -r -a terms <<<"$when"
      for term in "${terms[@]}"; do
        if [[ "$term" == \!* ]]; then
          has_flag "${term#!}" && matches=0
        else
          has_flag "$term" || matches=0
        fi
      done
    fi
    if ((matches)); then
      expected=$result
      why=${rest#\#}
      why=${why# }
      return
    fi
  done <expected.txt
}

# Called again by xargs below, once per lemma.
if [[ "${PROVE_ONE:-}" == 1 ]]; then
  lemma=$1
  log="$out/$flags.$lemma.log"
  status=0
  timeout "$timeout_s" tamarin-prover tunnel_v2.spthy "${options[@]}" \
    "--prove=$lemma" +RTS -N4 -RTS >"$log" 2>&1 || status=$?
  line=$(grep -E "^  $lemma \\((all-traces|exists-trace)\\):" "$log" | tail -1 || true)
  if ((status == 124)); then
    result="timeout"
  elif [[ "$line" == *": verified"* ]]; then
    result="verified"
  elif [[ "$line" == *": falsified"* ]]; then
    result="falsified"
  else
    result="error"
  fi
  expectation "$lemma"
  if [[ "$result" == error ]]; then
    state="error"
  elif [[ "$expected" == skip ]]; then
    state="unrecorded"
  elif [[ "$result" == "$expected" ]]; then
    state="ok"
  else
    state="CHANGED"
  fi
  note=""
  [[ "$state" == CHANGED ]] && note="   expected $expected"
  printf '%-10s %-9s %-55s %-10s %5ss%s\n' "$state" "$result" "$lemma" \
    "$(sed -n 's/.*(\([0-9]* steps\)).*/\1/p' <<<"$line")" "$SECONDS" "$note"
  [[ "$state" == ok || "$state" == unrecorded ]]
  exit
fi

# Tamarin drops the rest of an included file at its first syntax error, and
# says nothing. Count the lemmas it kept against the lemmas in the source.
parsed=$(tamarin-prover tunnel_v2.spthy "${options[@]}" --parse-only 2>/dev/null |
  sed -n 's/^lemma \([A-Za-z0-9_]*\).*/\1/p')
sources=(lemmas_common.spthy)
for flag in "${flag_list[@]}"; do
  case "$flag" in
    SESSION | PAIRING | V1 | STOREPIN)
      sources+=("lemmas_$(tr '[:upper:]' '[:lower:]' <<<"$flag").spthy")
      ;;
  esac
done
count=$(cat "${sources[@]}" | grep -c '^lemma ')
if [[ "$(grep -c . <<<"$parsed")" != "$count" ]]; then
  echo "error: ${sources[*]} hold $count lemmas, Tamarin parsed" \
    "$(grep -c . <<<"$parsed"): a syntax error in an included file" >&2
  exit 2
fi

if ((dry_run)); then
  echo "flags: $flags"
else
  echo "flags: $flags   timeout: ${timeout_s}s   logs: $out"
fi
if (($# == 0)); then
  lemmas=""
  skipped=""
  while read -r lemma; do
    expectation "$lemma"
    if [[ "$expected" == skip ]]; then
      skipped+="$why"$'\t'"$lemma"$'\n'
    else
      lemmas+="$lemma"$'\n'
    fi
  done <<<"$parsed"
  lemmas=${lemmas%$'\n'}
  # One line per skipped lemma, or one per reason when it has many.
  if [[ -n "$skipped" ]]; then
    printf '%s' "$skipped" | awk -F '\t' '
      { n[$1]++; names[$1] = names[$1] $2 "\n"; if (!($1 in seen)) { seen[$1]; order[++k] = $1 } }
      END {
        for (i = 1; i <= k; i++) {
          why = order[i]
          if (n[why] > 5) {
            printf "%-10s %-9s %-55s # %s\n", "skipped", "-", "(" n[why] " lemmas)", why
          } else {
            count = split(names[why], list, "\n")
            for (j = 1; j < count; j++)
              printf "%-10s %-9s %-55s # %s\n", "skipped", "-", list[j], why
          }
        }
      }'
  fi
else
  lemmas=$(printf '%s\n' "$@")
fi
if [[ -z "$lemmas" ]]; then
  exit 0
fi
if ((dry_run)); then
  while read -r lemma; do
    expectation "$lemma"
    printf '%-10s %-9s %s\n' "would try" "$expected" "$lemma"
  done <<<"$lemmas"
  exit 0
fi

# xargs exits non-zero when any lemma is CHANGED or in error.
PROVE_ONE=1 xargs -P "$jobs" -n 1 "./$(basename "$0")" \
  -t "$timeout_s" ${heuristic:+-H "$heuristic"} -o "$out" "$flags" <<<"$lemmas"
