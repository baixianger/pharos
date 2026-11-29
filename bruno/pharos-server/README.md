# Pharos Server (Bruno)

Cookie session against `https://pharos.constpi.com`. After sign-in, `sessionCookie` is written into gitignored `environments/local.bru` and reused on later runs.

```sh
cd bruno/pharos-server
cp environments/local.bru.example environments/local.bru

bru run auth/sign-in.bru --env local --env-var password="$PHAROS_BOOTSTRAP_OPERATOR_PASSWORD"
bru run directory -r --env local
```

Requires `bru` (`@usebruno/cli`). Do not commit `local.bru`.
