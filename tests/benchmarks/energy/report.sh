#!/bin/bash
# Summarize the macOS process counter CSVs. jq and awk ship with the tested macOS.
set -euo pipefail
export LC_ALL=C
if [ "$#" -eq 0 ]; then echo "Usage: $0 RUN_DIR..." >&2; exit 2; fi
echo 'trial,app,elapsed_s,estimated_J,mean_mW,cpu_pct_one_core,warmup_mean_mW,first_2min_mW,last_2min_mW'
for run in "$@"; do
    app=$(jq -er 'select(.same_container_start_times and .containers == 2 and .rows_seeded == 10000) | .app' "$run/run.json")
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
            FNR==1 {next}
            {sub(/\r$/, "")}
            NR==FNR {names[$1]=1; groupCPU+=$(NF-1); groupEnergy+=$NF; next}
            {
                t=$1+0
                if (n==0 && t!=0 || n>0 && (t<=prev || t-prev>10) || $4<0 || $5<0) fail("invalid sample")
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
