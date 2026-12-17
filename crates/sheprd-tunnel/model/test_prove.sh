#!/usr/bin/env bash
# Tests prove.sh's guard against the include files Tamarin silently truncates.
#
#   ./test_prove.sh
#
# Each case copies the model, breaks one included file the way a typo would,
# and requires prove.sh to stop with status 2 and name what went missing.
# Nothing is proven (prove.sh -n), so this takes a few seconds. It needs
# tamarin-prover on the PATH.
set -euo pipefail

cd "$(dirname "$0")"
work=$(mktemp -d "${TMPDIR:-/tmp}/tunnel-v2-model-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
failures=0

# fresh NAME: a new copy of the model, in $copy.
fresh() {
  copy="$work/$1"
  mkdir "$copy"
  cp ./*.spthy expected.txt prove.sh "$copy/"
}

# replace FILE OLD NEW: the first OLD in the copy's FILE becomes NEW.
replace() {
  OLD=$2 NEW=$3 perl -0pi -e 's/\Q$ENV{OLD}\E/$ENV{NEW}/ or die "no match\n"' "$copy/$1"
}

# expect NAME STATUS FLAGS [TEXT]: prove.sh -n FLAGS in the copy exits with
# STATUS and, when TEXT is given, mentions it on standard error.
expect() {
  local name=$1 want=$2 flags=$3 text=${4:-} status=0 errors
  errors=$("$copy/prove.sh" -n "$flags" 2>&1 >/dev/null) || status=$?
  if ((status != want)); then
    echo "FAIL $name: status $status, expected $want"
    failures=$((failures + 1))
  elif [[ -n "$text" && "$errors" != *"$text"* ]]; then
    echo "FAIL $name: standard error does not mention \"$text\":"
    echo "$errors"
    failures=$((failures + 1))
  else
    echo "ok   $name"
  fi
}

fresh intact
for flags in SESSION PAIRING SESSION,V1 SESSION,V1,RECHECK SESSION,PAIRING \
  SESSION,PAIRING,STOREPIN SESSION,PAIRING,STOREPIN,UNIQUEPIN SESSION,EXACTHASH; do
  expect "intact model, $flags" 0 "$flags"
done

# A rule that lost its colon: Tamarin keeps the rules before it and drops
# that rule and the rest of the file, with every lemma still there.
fresh rule
replace rules_session.spthy "rule Dial_Session_Finish:" "rule Dial_Session_Finish"
expect "rule include truncated" 2 SESSION "rule Listen_Session_Accept"
expect "rule include truncated, STOREPIN" 2 SESSION,PAIRING,STOREPIN "rule Dial_Session_Finish"

# The same in the last rule before the restrictions: they go as well.
fresh restriction
replace rules_v1.spthy "rule V1_Listen_First_Record:" "rule V1_Listen_First_Record"
expect "restrictions dropped" 2 SESSION,V1 "restriction v1_refused_once_minimum_is_2"
expect "restrictions dropped, RECHECK" 2 SESSION,V1,RECHECK \
  "restriction v1_rechecked_when_established"
expect "a broken file that is not included" 0 SESSION

# A misspelled keyword. On the last rule of a file no later rule goes
# missing, so only the line itself gives it away.
fresh keyword
replace rules_pairing.spthy "rule Listen_Pairing_Accept:" "rle Listen_Pairing_Accept:"
expect "misspelled keyword on the last rule" 2 SESSION,PAIRING,STOREPIN,UNIQUEPIN \
  "this line starts nothing known: rle Listen_Pairing_Accept"

# A newline right after "heuristic={...}" in a lemma's attributes.
fresh lemma
replace lemmas_session.spthy "lemma session_executable: exists-trace" \
  "lemma session_executable [heuristic={pq}
  ]: exists-trace"
expect "lemma include truncated" 2 SESSION "lemma session_dialer_auth_pq"

# A flag expression the guard cannot follow must stop it, not be guessed at.
fresh expression
replace tunnel_v2.spthy "#ifdef UNIQUEPIN" "#ifdef UNIQUEPIN & STOREPIN"
expect "unknown #ifdef form" 2 SESSION 'only "#ifdef FLAG" is understood'

if ((failures > 0)); then
  echo "$failures failed"
  exit 1
fi
echo "all passed"
