#!/bin/bash
# Summarize the macOS process counter CSVs. jq and awk ship with the tested macOS.
set -euo pipefail
export LC_ALL=C
if [ "$#" -eq 0 ]; then echo "Usage: $0 RUN_DIR..." >&2; exit 2; fi
echo 'trial,app,elapsed_s,estimated_J,mean_mW,cpu_pct_one_core,warmup_mean_mW,first_2min_mW,last_2min_mW'
for run in "$@"; do
    app=$(jq -er 'select(.same_container_start_times == true and .containers == 2 and .rows_seeded == 10000
        and .query_before_and_after == [{"id":10000,"value":"b7a782741f667201b54880c925faec4b"}]) | .app' "$run/run.json") ||
        { echo "Invalid trial metadata in $run/run.json" >&2; exit 1; }
    case "$app" in
        studio) required='smol-studio|smolvm-bin|smol-studio (bind watcher)' ;;
        docker) required='Docker Desktop|com.docker.backend|com.apple.Virtualization.VirtualMachine' ;;
        orbstack) required='OrbStack|OrbStack Helper' ;;
        *) echo "Unknown app: $app" >&2; exit 1 ;;
    esac
    for phase in warmup measurement; do
        duration=120
        if [ "$phase" = measurement ]; then duration=600; fi
        values=$(awk -F, -v duration="$duration" -v required="$required" '
            function fail(message) {print FILENAME ": " message > "/dev/stderr"; bad=1; exit 1}
            function integer(value) {return value ~ /^[0-9]+$/}
            function decimal(value) {return value ~ /^[0-9]+([.][0-9]+)?([eE][+-]?[0-9]+)?$/}
            {sub(/\r$/, "")}
            FNR==1 {
                expectedHeader = (FILENAME==ARGV[1] ? "executable,mean_footprint_MiB,cpu_ns,cpu_energy_nJ" : "elapsed_s,processes,footprint_bytes,cpu_delta_ns,cpu_energy_delta_nJ")
                if ($0!=expectedHeader) fail("unexpected CSV header")
                next
            }
            FILENAME==ARGV[1] {
                if (NF<4 || $1=="" || !decimal($(NF-2)) || !integer($(NF-1)) || !integer($NF))
                    fail("invalid process counters on line " FNR)
                names[$1]=1; groupCPU+=$(NF-1); groupEnergy+=$NF; next
            }
            {
                if (NF!=5 || !decimal($1) || !integer($2) || $2+0<1 || !integer($3) || !integer($4) || !integer($5))
                    fail("invalid sample fields on line " FNR)
                if (n==0 && ($4+0!=0 || $5+0!=0)) fail("nonzero initial counter delta")
                t=$1+0
                if (n==0 && t!=0 || n>0 && (t<=prev || t-prev>10)) fail("invalid sample")
                prev=t; cpu+=$4; energy+=$5; n++
                times[n]=t; energies[n]=energy
            }
            END {
                if (bad) exit 1
                split(required, expected, /[|]/)
                for (i in expected) if (!(expected[i] in names)) fail("missing process: " expected[i])
                if (n<2 || t<duration-3 || t>duration+3 || groupCPU!=cpu || groupEnergy!=energy)
                    fail("invalid interval or inconsistent process totals")
                if (duration==120) {printf "%.4f",energy/1e6/t; exit}
                first=1; last=1
                for (i=2;i<=n;i++) {
                    if ((times[i]-120)^2 < (times[first]-120)^2) first=i
                    if ((times[i]-t+120)^2 < (times[last]-t+120)^2) last=i
                }
                printf "%.3f,%.6f,%.4f,%.3f",t,energy/1e9,energy/1e6/t,cpu/1e7/t
                printf ",%.4f,%.4f",energies[first]/1e6/times[first],(energy-energies[last])/1e6/(t-times[last])
            }
        ' "$run/$phase-processes.csv" "$run/$phase.csv")
        if [ "$phase" = warmup ]; then warmup=$values; fi
    done
    IFS=, read -r elapsed joules mw cpu first last <<< "$values"
    printf '%s,%s,%s,%s,%s,%s,%s,%s,%s\n' "${run##*/}" "$app" "$elapsed" "$joules" "$mw" "$cpu" "$warmup" "$first" "$last"
done
