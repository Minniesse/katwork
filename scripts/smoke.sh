#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
export COMPOSE_FILE=docker-compose.yml:docker-compose.smoke.yml
export KATWORK_IMAGE=${KATWORK_IMAGE:-katwork-smoke:local}
env_file=${KATWORK_ENV_FILE:-"$root/.env"}
if [ ! -e "$env_file" ]; then KATWORK_ENV_FILE="$env_file" scripts/init-env.sh; fi
cargo test -p katwork-server --locked --test e2e_compose first_run_and_profile_configuration -- --ignored --exact
# One image serves every isolated test project, including migrate.
docker compose --env-file "$env_file" build katwork
cargo test -p katwork-server --locked --test e2e_compose -- --ignored --test-threads=1 --skip first_run_and_profile_configuration --skip upgrade_from_previous_release
printf '%s\n' 'SMOKE OK'
