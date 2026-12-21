import { on, off } from "../shell/registry.js";
import { api } from "../shell/api.js";

/** The settings view: shows the settings, saves the form, follows changes. */
export async function mount(root) {
  const form = root.querySelector("form");
  const status = root.querySelector(".status");

  async function refresh() {
    const s = await api("/api/settings");
    form.elements.concurrency.value = String(s.concurrency);
    form.elements.autoPost.checked = Boolean(s.auto_post);
  }

  on("settings.changed", refresh);
  await refresh();

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    status.textContent = "Saving...";
    try {
      const on = form.elements.autoPost.checked;
      const concurrency = Number(form.elements.concurrency.value);
      await api("/api/settings", { method: "PUT", body: { auto_post: on, concurrency } });
      status.textContent = on ? "Saved. Automatic posting is on." : "Saved. Automatic posting is off.";
    } catch (err) {
      status.textContent = `Could not save: ${err.message}`;
    }
  });

  return () => off("settings.changed", refresh);
}
