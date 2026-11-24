#!/bin/bash
# Print the middle observation for each of three fresh launches per desktop.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export LC_ALL=C
awk -F '\t' '
    NR==1 {
        if ($0 != "trial\tcontext\tlaunch_ms\tclean_build_ms\tedit_to_response_ms") exit 1
        next
    }
    {
        ctx=$2
        if (NF != 5 || $1 == "" || (ctx!="smol" && ctx!="orbstack" && ctx!="desktop-linux") || seen[$1]++) {bad=1; exit}
        count[ctx]++
        for (i=3; i<=5; i++) {
            if ($i !~ /^[1-9][0-9]*$/) {bad=1; exit}
            v=$i+0
            sum[ctx,i]+=v
            if (count[ctx]==1 || v<lo[ctx,i]) lo[ctx,i]=v
            if (count[ctx]==1 || v>hi[ctx,i]) hi[ctx,i]=v
        }
    }
    END {
        if (bad || count["smol"]!=3 || count["desktop-linux"]!=3 || count["orbstack"]!=3) {
            print "Expected three complete, uniquely identified trials per desktop." > "/dev/stderr"; exit 1
        }
        split("smol desktop-linux orbstack", apps, " ")
        print "context\tlaunch_s\tclean_build_s\tedit_to_response_s"
        for (a=1; a<=3; a++) {
            ctx=apps[a]; printf "%s",ctx
            for (i=3; i<=5; i++) printf "\t%.2f",(sum[ctx,i]-lo[ctx,i]-hi[ctx,i])/1000
            printf "\n"
        }
    }' "${1:-$here/results/samples.tsv}"
