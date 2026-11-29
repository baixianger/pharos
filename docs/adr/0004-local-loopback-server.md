---
summary: Local Server access uses an explicit canonical loopback HTTP origin; remote deployments continue to require HTTPS.
---

# Explicit local Server origin

The single-machine Server supports an explicit local mode using HTTP only on a canonical loopback origin with an explicit port. The listener must match that origin, and Host and trusted Origin checks remain exact. Better Auth uses an HttpOnly, SameSite=Lax cookie for the local HTTP origin. This permits a browser and the Server to share one local origin without a locally trusted certificate; network-accessible deployments continue to use HTTPS.
