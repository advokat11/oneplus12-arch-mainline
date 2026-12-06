#!/bin/sh
# ModemManager drives the primary GW subscription only. With two SIMs the
# modem may boot with the active card provisioned as the secondary one
# (dual-SIM), leaving the primary session empty: move it over.
# Not persistent (rmtfs runs read-only), so this runs on every boot.
Q="qmicli -d qrtr://0"
for i in $(seq 1 30); do qrtr-lookup | grep -q "User Identity Module" && break; sleep 1; done
for i in $(seq 1 10); do
	st=$($Q --uim-get-card-status 2>/dev/null) && break
	sleep 1
done
echo "$st" | grep -q "Primary GW:.*session doesn't exist" || exit 0
sec=$(echo "$st" | sed -n "s/.*Secondary GW: slot '\([0-9]\)', application '\([0-9]\)'.*/\1 \2/p")
[ -n "$sec" ] || exit 0
set -- $sec
# AID of application $2 in slot $1
aid=$(echo "$st" | awk -v s="Slot [$1]:" -v a="Application [$2]:" '
	$0 ~ /^Slot \[/ { in_s = ($0 == s) }
	in_s && index($0, a) { in_a = 1 }
	in_s && in_a && /Application ID:/ { getline; gsub(/[ \t]/, ""); print; exit }')
[ -n "$aid" ] || exit 1
$Q --uim-change-provisioning-session="session-type=secondary-gw-provisioning,activate=no"
$Q --uim-change-provisioning-session="session-type=primary-gw-provisioning,activate=yes,slot=$1,aid=$aid"
