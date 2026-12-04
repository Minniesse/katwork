#!/usr/bin/env bash
set -u

project=${COMPOSE_PROJECT_NAME:?}
temp=${RUNNER_TEMP:?}
[[ "$project" =~ ^katwork-ci-[0-9]+-[0-9]+-(test|load|e2e|upgrade_from_previous_release)$ ]] || exit 2

status=0
# The workspace and its Compose files may be incomplete after cancellation.
for kind in container volume network; do
    case "$kind" in
        container) list=(--all); remove=(--force --volumes); field=ID ;;
        volume) list=(); remove=(); field=Name ;;
        network) list=(); remove=(); field=ID ;;
    esac
    rows=$(docker "$kind" ls "${list[@]}" --filter label=com.docker.compose.project \
        --format "{{.Label \"com.docker.compose.project\"}} {{.$field}}") || status=1
    while read -r owner resource; do
        if [[ "$owner" == "$project" || "$owner" == "$project"-* ]]; then
            docker "$kind" rm "${remove[@]}" "$resource" || status=1
        fi
    done <<< "$rows"
done

postgres=$(docker container ls --all --quiet --filter "name=^/$project-postgres$") || status=1
if [[ -n "$postgres" ]]; then
    docker container rm --force --volumes "$postgres" || status=1
fi

for image in "${KATWORK_IMAGE:?}" "${KATWORK_PREVIOUS_IMAGE:-}"; do
    [[ -n "$image" ]] || continue
    tagged=$(docker image ls --quiet --filter "reference=$image") || status=1
    if [[ -n "$tagged" ]]; then
        docker image rm "$image" || status=1
    fi
done

if [[ -e "$temp/$project" ]]; then
    rm -rf -- "$temp/$project" 2>/dev/null || sudo -n rm -rf -- "$temp/$project" || status=1
fi
exit "$status"
