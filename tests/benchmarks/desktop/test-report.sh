#!/bin/bash
# Rebuild the published summary from the original per-sample and process counters.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
for dir in "$here" "$here"/../orbstack/kubernetes-{off,on} "$here/../m1-mini/http"; do
    mkdir trials
    awk -F, 'NR>1 {print $1}' "$dir/trials.csv" | sort -u | while read -r id; do mkdir "trials/$id"; done
    awk -F, 'NR>1 && $8!="" {f="trials/" $1 "/startup.csv"; print "compose_to_HTTP_ready_s" >f;print $8 >>f;close(f)}' "$dir/trials.csv"
    for table in samples processes; do
        suffix=.csv
        if [[ $table == processes ]]; then suffix=.processes.csv; fi
        awk -F, -v suffix="$suffix" '
            {id=$1;phase=$3;sub(/^[^,]*,[^,]*,[^,]*,/,"")}
            NR==1 {header=$0;next}
            {f="trials/" id "/" phase suffix; if(!seen[f]++) print header >f; print >>f;close(f)}
        ' "$dir/$table.csv"
    done
    bash "$here/report.sh" --publish out trials/* >/dev/null
    for table in samples processes; do
        diff <(sort "$dir/$table.csv") <(sort "out/$table.csv")
    done
    # Round for differences in floating-point serialization.
    normalize() {
        awk -F, 'NR>1 {printf "%s,%s,%s",$1,$2,$3;for(i=4;i<=8;i++)printf ",%.8f",$i;print ""}' "$1" | sort
    }
    diff <(normalize "$dir/trials.csv") <(normalize out/trials.csv)
    rm -r out trials
done
