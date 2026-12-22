// The thin client: every call to the server goes through here. An error
// answer ({"error": "..."}) becomes a thrown Error with that sentence.
// When the session has ended (401) the page is asked to sign in again
// (session.js, through onUnauthorized) and the call is then made once more.

let unauthorized = null;
export function onUnauthorized(fn) {
  unauthorized = fn;
}

async function call(method, path, body, again = false) {
  const res = await fetch("/api" + path, {
    method,
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }
  if (res.status === 401 && path !== "/session" && !again && unauthorized && (await unauthorized())) return call(method, path, body, true);
  if (!res.ok) throw new Error((data && data.error) || `The server answered ${res.status}.`);
  return data;
}

export const get = (path) => call("GET", path);
export const post = (path, body) => call("POST", path, body);
export const put = (path, body) => call("PUT", path, body);
export const del = (path) => call("DELETE", path);
