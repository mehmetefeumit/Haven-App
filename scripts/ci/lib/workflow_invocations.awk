# One line per invocation of a script found in a `run:` block of a workflow:
# `<enforcing|selftest>\t<ok|the reason the step will not enforce>\t<step name>`.
#
# Shared by check_privacy_invariants.sh (rule 6: a cited guard is wired) and
# run_guards.sh (a script declared as run by another workflow is run there),
# so the two cannot disagree about what counts as an invocation. The reasons
# a step is read as it is are in check_privacy_invariants.sh, above its
# workflow_invocations().
#
# Variables:
#   esc     the script path as an ERE, backslashes doubled (awk -v resolves
#           escape sequences, so a single `\.` would reach the program as `.`)
#   launch  the ERE of the command that runs it; default `bash`
BEGIN { if (launch == "") launch = "bash" }
function indent(s) { match(s, /^[[:space:]]*/); return RLENGTH }
function pad(k,   s) { s = ""; while (length(s) < k) s = s " "; return s }
function value(s,   v) {
  sub(/^[[:space:]]*[A-Za-z_-]+:[[:space:]]*/, "", s)
  v = s
  sub(/[[:space:]]+$/, "", v)
  if (v ~ /^".*"$/ || v ~ /^'.*'$/) v = substr(v, 2, length(v) - 2)
  return v
}
# Shell text with quoted segments and comments removed, then split at every
# command separator, so a match can be required at a command POSITION.
function commands(text,   i, m, out, line, q, res, ch, j, nl) {
  nl = split(text, RL, "\n")
  out = ""
  for (i = 1; i <= nl; i++) {
    line = RL[i]
    if (heredoc != "") {                       # inside a <<EOF body: data, not code
      if (line ~ ("^[[:space:]]*" heredoc "[[:space:]]*$")) heredoc = ""
      continue
    }
    res = ""; q = ""
    for (j = 1; j <= length(line); j++) {
      ch = substr(line, j, 1)
      if (q != "") { if (ch == q) q = ""; continue }
      if (ch == "\"" || ch == "'") { q = ch; res = res " "; continue }
      if (ch == "#") break
      res = res ch
    }
    if (res ~ /<<-?[A-Za-z_'"]/) {
      m = res
      sub(/.*<<-?/, "", m)
      gsub(/[^A-Za-z0-9_].*/, "", m)
      if (m != "") heredoc = m
    }
    out = out "\n" res
  }
  gsub(/[;&|()]/, "\n", out)
  gsub(/(^|[ \t])(then|else|elif|do)[ \t]/, "\n", out)
  return out
}
{ L[NR] = $0 }
END {
  ns = 0
  for (i = 1; i <= NR; i++) {
    if (L[i] ~ /^[[:space:]]*-[[:space:]]+(name|id|uses|run|if|shell|env|with|working-directory|continue-on-error|timeout-minutes):/) {
      ns++; ss[ns] = i
      match(L[i], /^[[:space:]]*-[[:space:]]+/); ki[ns] = RLENGTH
    }
  }
  for (k = 1; k <= ns; k++) {
    start = ss[k]; stop = (k < ns ? ss[k + 1] - 1 : NR); ind = ki[k]
    cond = ""; coe = ""; stepname = "(unnamed step)"; runtext = ""; inrun = 0
    for (j = start; j <= stop; j++) {
      line = L[j]
      if (j == start) line = pad(ind) substr(line, ind + 1)
      if (inrun) {
        if (line ~ /^[[:space:]]*$/) { runtext = runtext "\n"; continue }
        if (indent(line) > ind) { runtext = runtext "\n" line; continue }
        inrun = 0
      }
      if (indent(line) != ind || line ~ /^[[:space:]]*#/) continue
      if (line ~ /^[[:space:]]*name:/) { stepname = value(line); continue }
      if (line ~ /^[[:space:]]*if:/) { cond = value(line); continue }
      if (line ~ /^[[:space:]]*continue-on-error:/) { coe = value(line); continue }
      if (line ~ /^[[:space:]]*run:/) {
        v = value(line)
        if (v ~ /^[|>]/) inrun = 1; else runtext = runtext "\n" v
        continue
      }
    }
    why = "ok"
    if (coe ~ /^(true|yes|on)$/) why = "the step is continue-on-error: true, so its failure cannot fail the job"
    else if (cond != "" && cond !~ /^\$\{\{[[:space:]]*!cancelled\(\)[[:space:]]*&&[[:space:]]*steps\.[A-Za-z0-9_-]+\.outcome[[:space:]]*==[[:space:]]*'success'[[:space:]]*\}\}$/)
      why = "the step is conditional on `" cond "`, which is not the standard guard condition"
    heredoc = ""
    cmds = commands(runtext)
    nc = split(cmds, C, "\n")
    for (c = 1; c <= nc; c++) {
      if (C[c] !~ ("^[[:space:]]*" launch "[[:space:]]+([^[:space:]]*/)?" esc "([[:space:]]|$|\\\\)")) continue
      kind = (C[c] ~ ("^[[:space:]]*" launch "[[:space:]]+([^[:space:]]*/)?" esc "[[:space:]]+--self-test[[:space:]]*$")) ? "selftest" : "enforcing"
      printf "%s\t%s\t%s\n", kind, why, stepname
    }
  }
}
