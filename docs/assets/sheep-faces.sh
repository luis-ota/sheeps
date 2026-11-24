#!/usr/bin/env sh
# Static preview of the Sheeps pixel-art faces used by the TUI study.

bg=$(printf '\033[48;2;16;24;20m')
ink=$(printf '\033[38;2;235;239;224m')
wool=$(printf '\033[38;2;252;252;248m')
face=$(printf '\033[38;2;91;69;54m')
blush=$(printf '\033[38;2;242;151;166m')
honey=$(printf '\033[38;2;246;205;116m')
mint=$(printf '\033[38;2;139;221;181m')
lav=$(printf '\033[38;2;190;170;235m')
shadow=$(printf '\033[38;2;165;168;164m')
bg_face=$(printf '\033[48;2;91;69;54m')
bg_purple=$(printf '\033[48;2;170;145;220m')
bg_skin=$(printf '\033[48;2;232;186;168m')
reset=$(printf '\033[0m')

if [ "${1:-}" = "--plain" ] || [ -n "${NO_COLOR:-}" ]; then
    cat <<'EOF'
SHEEPS · plain preview

Base
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀

Bow
 ▄▀█▀▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀

Crown
 ▄ ▄ ▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀

Flower
    ▄
  ▄▀█▀
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀

Headphones
 ▄▀▀▀▀▀▀▄
▓██▀▀▀▀██▓
▓█▄▀  ▀▄█▓
 ▀██▄▄██▀

Top Hat
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀

Witch Hat
   ▄█
 ▄▄▄▄▄▄
██▀▀▀▀██
█▄▀  ▀▄█
▀██▄▄██▀
EOF
    exit 0
fi

printf '%b' "${bg}${ink}SHEEPS · new faces\n\n${ink}Base\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n\n${ink}Bow\n${blush} ▄▀█▀▄\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n\n${ink}Crown\n${honey} ▄ ▄ ▄\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n\n${ink}Flower\n${blush}    ▄\n${mint}  ▄${blush}▀${honey}█${blush}▀\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n\n${ink}Headphones\n${lav} ▄▀▀▀▀▀▀▄\n${lav}▓${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██${lav}▓\n${lav}▓${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█${lav}▓\n${lav} ▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${lav}▀\n\n${ink}Top Hat\n${shadow} ▄${bg_face}▄▄▄▄${bg}${shadow}▄\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n\n${ink}Witch Hat\n${lav}   ▄█\n${mint} ▄${bg_purple}▄▄▄▄${bg}${mint}▄\n${wool}██${bg_skin}${wool}▀▀▀▀${bg}${wool}██\n${wool}█${bg_skin}${wool}▄${face}▀  ${face}▀${wool}▄${bg}${wool}█\n${shadow}▀${wool}██${bg_skin}${wool}▄▄${bg}${wool}██${shadow}▀\n${reset}"
