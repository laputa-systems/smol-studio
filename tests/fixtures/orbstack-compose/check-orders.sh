#!/bin/sh
set -eu
total=$(psql -XAt -v ON_ERROR_STOP=1 -c 'SELECT sum(quantity) FROM orders')
[ "$total" = 99 ]
printf 'Order total: %s\n' "$total"
