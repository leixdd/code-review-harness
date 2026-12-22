// Signs a recording's browser in before it starts, for a server that has
// accounts: REC_NAME and REC_PASSWORD (an admin's, for the recordings that
// change settings). Without REC_NAME nothing is done, as a server on this
// machine with no account needs no sign-in. The page's own requests and the
// recorder's (ctx.request) then carry the session.
module.exports = async function signIn(ctx, base) {
  const { REC_NAME: name, REC_PASSWORD: password } = process.env;
  if (!name) return;
  const r = await ctx.request.post(base + "/api/session", { data: { name, password: password || "" } });
  if (!r.ok()) throw new Error(`signing in as ${name}: ${r.status()} ${await r.text()}`);
};
