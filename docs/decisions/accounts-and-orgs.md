# Accounts and organizations (decided, interview 2026-12-05)

Nick, 2026-12-05: "it's about time to incorporate user preferences,
progress, and programs ... Users must be able to enjoy organizations based
off of their email for enterprise-type usage." Five interview rounds
settled the shape below. Nothing here is built. The cards are in TODO.md,
section "Accounts and organizations".

This supersedes one line of docs/decisions/local-user-settings.md ("What
I would not do: sync through the relay or a cloud account") for the web
only. A Skipper's local accounts, its offline sign-in and everything else
in that proposal stand.

## The decisions (Nick's answers)

| Question | Answer |
|---|---|
| Where accounts and orgs live | A hosted account service. Skippers keep their local accounts and run with no internet; an org can claim one later |
| First user to serve | The playground visitor (the simulation in the browser) |
| How a person proves who they are | A code sent to their email (no passwords) |
| How alice@acme.com joins Acme | Acme claims acme.com once; from then on every verified @acme.com sign-in joins Acme as a member |
| What "progress" means | The Agent's habits (decided 2026-11-25: they live with the account) |
| Where a signed-in visitor's programs live | The account is the true copy and the browser is a cache. Offline edits sync when the page reconnects, and a diverged copy is kept beside the newer one, never dropped |
| Who sees a program inside an org | Every member, by default |
| Who owns programs made under a work email | The org. They stay when the person leaves, and personal work moves in when the domain is claimed |
| Where the service's code lives | agent-relay: its own function, tables and role beside the relay, as the demo route is split today |
| Identity core | Our own Rust on AWS (SES, DynamoDB). SSO and SCIM wait for an enterprise that asks; then WorkOS for those alone, with Nick's OK first |
| Claude for a signed-in person | A metered daily allowance through the relay. Orgs buy more later. The own-key route stays |
| Org admin in the first release | Members with removal; owner, admin and member roles; "require org sign-in" for a claimed domain. No audit log download yet |
| People outside the domain (integrators) | Guests by invitation: they see only what is shared with them, are marked as guests, and switch between orgs |
| Shops on gmail.com and other public domains | Invite-only team orgs (no domain, no auto-join) |
| Proving a domain | A DNS TXT record, a confirmation to a role mailbox at the domain, or by hand by advin |
| Skippers in the first release | Untouched. The data model leaves room for an org to claim a box and for org sign-in on it with an offline credential |
| Signed out in the playground | Simulation, editing and browser-stored projects stay open. Describe and the Agent need an account (or the visitor's own key) |
| Sign-up | Open, with guards: disposable domains refused, a per-person allowance capped per domain per day, a smaller allowance on public domains |
| Who sees a person's habits | Only that person, who can clear them one at a time or all at once. They leave with the account, not with org programs |
| Where sign-in and admin screens live | Plain HTML pages on the site (/account/); the canvas shows who is signed in and opens them |

## Choices taken without asking (reversible, `decided:` on the cards)

- **Sign-in code.** Eight digits, ten minutes, five tries, one live code
  per browser that asked (a code works only in the browser it was asked
  from), rate-limited per address and per client. The email also carries
  a link that fills the code in, for the same browser. Only the code's
  hash is stored. (Built 2026-12-06; six digits and one code per address
  were the first plan, changed in review. The contract is agent-relay's
  docs/accounts-protocol.md.)
- **Session.** A 32-byte token in an `HttpOnly`, `Secure`, `SameSite=Lax`
  cookie on the API host, held server-side as its SHA-256 (as a box's
  sessions are). Thirty days rolling. Removal from an org, a role change
  and sign-out end it at once.
- **Hosts.** The site stays at helmsman.advin.io; the API is an advin.io
  name beside it (`api.helmsman.advin.io`), so the cookie is same-site
  and CORS names exactly the site's origins, credentials allowed. Mail
  goes from the advin.io SES identity (verified, production access, in
  us-east-1, checked 2026-12-05).
- **Addresses.** Compared lowercased and trimmed. No provider-specific
  folding (gmail dots and plus tags); the per-domain cap is the guard.
  Disposable and public domain lists are vendored text files in the
  repo, updated by hand: no dependency.
- **Role mailboxes for a domain claim.** The five names certificate
  authorities accept (admin, administrator, webmaster, hostmaster,
  postmaster). `it@` was in the question but is not on that list, so it is
  left out (needs a SOURCES.md entry when built).
- **"Require org sign-in"** (a claimed domain's switch, off by default):
  with it on, an @acme.com address cannot create or join a team org. It
  can still be a guest elsewhere, because that is someone else's org
  inviting it.
- **A domain claimed after the fact.** The personal spaces of @acme.com
  people move into Acme, and each person gets an email saying so. A
  team org whose members are all @acme.com is offered to the claimer to
  merge; mixed team orgs are left alone.
- **A private program.** Org-visible is the default; the author may mark
  one program "only me". Admins still see it, and sign-in says so.
- **Programs at rest.** The project `.zip` that helmsman-project already
  writes, byte for byte (the same file as the download), in S3, with a
  version in DynamoDB. A save names the version it started from; a
  mismatch keeps both copies, the other one named "(conflict, <date>,
  <who>)". Anonymous browser projects are offered for import at the
  first sign-in.
- **Settings.** The same typed `Settings` record as `settings-on-device`,
  so a box and the account share one schema when a box is linked later.
- **Leaving.** Removing a person ends their sessions. Their org programs
  stay; their settings and habits go with their account. Deleting an
  account removes its personal data within 30 days.
- **Logs.** Person and org ids only; no address, code or program text in
  CloudWatch.
- **Staging first.** Every phase lands on agent-relay-staging and
  staging.helmsman.advin.io before production, through `make staging`.

## The shape

```
 helmsman.advin.io (static)            api.helmsman.advin.io (agent-relay stack)
 ┌──────────────────────────┐  cookie  ┌──────────────────────────────────────┐
 │ /account/  sign-in, org, │◄────────►│ accounts fn: codes, sessions, people,│
 │            members, dom. │          │   orgs, roles, invites, domains      │
 │ /playground/ canvas      │◄────────►│ programs: S3 zip + version (Dynamo)  │
 │   badge, sync, Describe  │          │ settings + habits (per person)       │
 └──────────────────────────┘          │ relay: per-person / per-domain budget│
                                       └──────────────┬───────────────────────┘
                                                      │ SES (advin.io)
 Skipper: unchanged in v1 (local accounts, offline).  ▼ sign-in codes, claim mail
 Later: an org claims it through pairing; org people sign in with a cached credential.
```

## Phases

| # | What | Repo | Size |
|---|---|---|---|
| 1 | Identity: email codes over SES, sessions, people, disposable-domain refusal; /account/ sign-in page; the canvas badge | agent-relay, helmsman | 1.5 w |
| 2 | Orgs: team orgs, invitations, guests, roles, member removal, domain claims (DNS TXT, role mailbox, by hand), auto-join, require org sign-in, personal spaces moved at a claim | agent-relay, helmsman | 2 w, security review |
| 3 | Programs: the account as the true copy, sync from the canvas with conflict copies, import at first sign-in, the org's program list, guests' shared list | agent-relay, helmsman | 2 w |
| 4 | Claude for signed-in people: per-person allowance, per-domain cap, smaller on public domains; Describe needs sign-in or an own key; the anonymous route retired | agent-relay, helmsman | 1 w |
| 5 | Settings and habits on the account: the Settings record, habits stored, shown and cleared | agent-relay, helmsman | 1 w |

About 7.5 weeks of work. 1 comes before everything; 2 and 3 can run side
by side after it; 4 and 5 after 1. Anything that changes the stack's IAM,
tables or DNS is a draft PR for Nick. Phase 4 changes what a visitor
meets on the live site (the free route closes), so it ships last and with
Nick's `make ship`.

Later, not in v1: an org claims a Skipper and its people sign in there
offline; the admin's audit log download; SSO and SCIM; org billing.

## What a user reads

Voice rules hold: no "agent" on the marketing pages, plain error text
that says what was not done (CLAUDE.md, "Errors a user meets"). The home
page keeps "no cloud to run the machine", which stays true: an account
is for the playground and for keeping programs, never for running a
Skipper. docs/security gains a section on what an account keeps and who
can see it. Each new route and page gets its docs/FEATURES.md row and
journey.
