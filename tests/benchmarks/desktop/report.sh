#!/bin/bash
# Summarize published trial CSVs, or assemble new trial directories using the original CSV schemas.
set -euo pipefail
export LC_ALL=C
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
publish=''
if [[ ${1:-} == --publish ]]; then publish=${2:?Missing new output directory}; shift 2; fi
(( $# )) || { echo 'Usage: report.sh [--publish NEW_DIRECTORY] TRIAL_DIRECTORY... | trials.csv' >&2; exit 2; }
header='trial,app,phase,median_footprint_MiB,cpu_pct_one_core,cpu_energy_J,window_s,compose_to_HTTP_ready_s'
printf '%s\n' "$header" >"$tmp/trials.csv"
for path in "$@"; do
    if [[ -f $path && -z $publish ]]; then
        [[ $(head -1 "$path" | tr -d '\r') == "$header" ]]
        tail -n +2 "$path" >> "$tmp/trials.csv"
        continue
    fi
    id=$(basename "$path")
    [[ -d $path && $id =~ ^[DSO][a-zA-Z0-9_-]*$ ]] || exit 2
    case "$id" in D*) app='Docker Desktop';; S*) app='Smol Studio';; O*) app='OrbStack';; esac
    if [[ -f $path/empty_desktop.csv ]]; then phases=(empty_desktop); else phases=(idle_service hash_8GiB); fi
    for phase in "${phases[@]}"; do
        prefix="$id,$app,$phase"
        samples="$path/$phase.csv"
        mem=$(awk -F, 'NR>1 {print $3}' "$samples" | sort -n | awk '{v[NR]=$1} END{if(NR<2) exit 1; printf "%.12f",(v[int((NR+1)/2)]+v[int((NR+2)/2)])/2/1048576}')
        startup=''
        if [[ $phase == idle_service ]]; then
            startup=$(awk 'NR==2 {gsub(/\r/,"");print}' "$path/startup.csv")
            [[ $startup =~ ^[0-9]+([.][0-9]+)?$ ]]
        fi
        awk -F, -v p="$prefix" -v m="$mem" -v s="$startup" '
            NR==2 {first=$1}
            NR>1 {cpu+=$4;energy+=$5;last=$1}
            END {t=last-first; if(t<=0)exit 1;printf "%s,%s,%.12f,%.12f,%.12f,%s\n",p,m,cpu/1e7/t,energy/1e9,t,s}
        ' "$samples" >> "$tmp/trials.csv"
        if [[ -n $publish ]]; then
            for table in samples processes; do
                source=$samples
                if [[ $table == processes ]]; then source="$path/$phase.processes.csv"; fi
                if [[ ! -e $tmp/$table.csv ]]; then
                    printf 'trial,app,phase,%s\n' "$(head -1 "$source" | tr -d '\r')" >"$tmp/$table.csv"
                fi
                awk -v p="$prefix" 'NR>1 {sub(/\r$/,"");print p "," $0}' "$source" >>"$tmp/$table.csv"
            done
        fi
    done
done
# The trial table contains only unquoted identifiers and numeric fields.
jq -Rrs '
    def median: sort | length as $n | (.[(($n-1)/2|floor)] + .[($n/2|floor)])/2;
    split("\n") | map(rtrimstr("\r")|select(length>0)|split(",")) |
    .[0] as $header | .[1:] |
    if length==0 then error("No trials") else . end |
    group_by(.[1:3])[] as $rows | range(3;8) as $i |
    [$rows[][ $i ] | select(.!="") | tonumber] | select(length>0) |
    [$rows[0][1],$rows[0][2],$header[$i],median,length] | @tsv
' "$tmp/trials.csv"
if [[ -n $publish ]]; then
    mkdir "$publish"
    cp "$tmp/"*.csv "$publish/"
fi
