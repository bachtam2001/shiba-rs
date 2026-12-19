# Deploying to bachtam2001-dell

A push to `main` builds `ghcr.io/bachtam2001/shiba-rs:latest` (`.github/workflows/deploy.yml`).
The Dell pulls it itself; GitHub never connects to the server.

On the Dell, `/root/shiba` holds `compose.yml` (this folder's), `.env`, and `data/`. A cron line
redeploys every 2 minutes, recreating the container only when the image changed:

```
*/2 * * * * cd /root/shiba && docker compose pull -q && docker compose up -d >/dev/null 2>&1
```

Logs: `docker compose -f /root/shiba/compose.yml logs -f`. Roll back by pinning `image:` to a
`:<commit sha>` tag.
