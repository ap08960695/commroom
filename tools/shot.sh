#!/bin/bash
# Example: xvfb-run -s "-screen 0 1280x800x24" tools/shot.sh $PWD/target/debug/commroom /tmp/x.png 26 148   (rail page buttons start near y=148, 40 px apart)
# shot.sh <binary> <out.png> [x y]...  : run demo under Xvfb, click points, screenshot
B=$1; O=$2; shift 2
HOME=$(mktemp -d) $B --demo & P=$!
sleep 3
while [ $# -ge 2 ]; do W=$(xdotool search --pid $P | tail -1); xdotool mousemove $1 $2 click 1; sleep 1; shift 2; done
import -window root $O; kill $P
