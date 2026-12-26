# Mutual TLS test fixtures

Test material only: a private certificate authority, a server pair for
`localhost` / `127.0.0.1`, and a client pair in every form the API
Client reads (FEAT-0203). Nothing here protects anything. The
authority's key was deleted after signing, so no further certificate
can be made for it. All expire in 2126.

| File | What |
|---|---|
| `ca.pem` | the authority's certificate |
| `server.pem`, `server.key` | the test server's pair |
| `client.pem`, `client.key` | the client's pair, the key PKCS#8 |
| `client-both.pem` | certificate and key in one file |
| `client-enc.key` | the key as encrypted PKCS#8 (PBES2, AES-256) |
| `client-legacy.key` | the key encrypted the old PEM way, which is refused |
| `client.pfx` | PKCS#12, as OpenSSL 3 writes it |
| `client-legacy.pfx` | PKCS#12 with `-legacy` (RC2-40, 3DES, SHA-1) |

The passphrase of the encrypted files is `fixture-passphrase`.

Made with OpenSSL 3.5: P-256 keys (`ecparam -genkey`, `pkcs8 -topk8
-nocrypt`), `req -x509` for the authority, `x509 -req` with
`extendedKeyUsage` `serverAuth` / `clientAuth` and, for the server,
`subjectAltName=DNS:localhost,IP:127.0.0.1`; `pkcs8 -topk8 -v2
aes-256-cbc`, `ec -aes256`, `pkcs12 -export` and `pkcs12 -export
-legacy` for the client's other forms.
