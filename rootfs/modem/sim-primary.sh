#!/bin/sh
# ModemManager drives the modem's primary GW subscription only, and the modem
# (dual-SIM) does not always boot with the wanted card there: put the USIM of
# physical slot $1 (default 1) into the primary session.
# Not persistent (rmtfs runs read-only), so this runs on every boot.
slot=${1:-1}
Q="qmicli -d qrtr://0"
for i in $(seq 1 30); do qrtr-lookup | grep -q "User Identity Module" && break; sleep 1; done
usim_aid() {
	echo "$st" | awk -v s="Slot [$slot]:" '
		/^Slot \[/ { in_s = ($0 == s) }
		in_s && /Application type:.*usim/ { u = 1 }
		in_s && u && /Application ID:/ { getline; gsub(/[ 	]/, ""); print; exit }'
}
# the card's applications show up a few seconds after the modem
for i in $(seq 1 30); do
	st=$($Q --uim-get-card-status 2>/dev/null) && aid=$(usim_aid) && [ -n "$aid" ] && break
	sleep 1
done
[ -n "$aid" ] || { echo "no USIM in slot $slot"; exit 1; }
# ModemManager handles one card: with the other one powered it keeps seeing a
# "new" SIM on enable and re-creates the modem. Power the other slots off.
for s in $(echo "$st" | sed -n 's/^Slot \[\([0-9]\)\]:$/\1/p'); do
	[ "$s" = "$slot" ] || $Q --uim-sim-power-off=$s >/dev/null
done
echo "$st" | grep -q "Primary GW:   slot '$slot'" && exit 0
echo "$st" | grep -q "Primary GW:   session doesn't exist" ||
	$Q --uim-change-provisioning-session="session-type=primary-gw-provisioning,activate=no"
echo "$st" | grep -q "Secondary GW: slot '$slot'" &&
	$Q --uim-change-provisioning-session="session-type=secondary-gw-provisioning,activate=no"
$Q --uim-change-provisioning-session="session-type=primary-gw-provisioning,activate=yes,slot=$slot,aid=$aid"
