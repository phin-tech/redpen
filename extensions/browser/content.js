// Puts an Open in Red Pen button on GitHub's pull request pages.
// GitHub moves between pages without loading them and redraws its header as it likes, so the button is put back
// whenever it goes missing, rather than once at load.

const BUTTON_ID = "redpen-open";

// Where the button goes, most wanted first: the header's actions, beside Edit and Code, in the older pages and the
// newer React ones. If GitHub renames them all, the button floats in the corner instead of disappearing.
const HEADER_ACTIONS = [
  ".gh-header-actions",
  '[data-component="PH_Actions"]',
  '[class*="PageHeader-Actions"]',
];

function button(address) {
  const link = document.createElement("a");
  link.id = BUTTON_ID;
  link.href = redpenLink(address);
  link.dataset.pull = address;
  link.title = "Open this pull request in Red Pen";
  link.className = "btn btn-sm redpen-open";
  const icon = document.createElement("img");
  icon.src = chrome.runtime.getURL("icons/icon-32.png");
  icon.alt = "";
  icon.width = 16;
  icon.height = 16;
  link.append(icon, document.createTextNode("Open in Red Pen"));
  return link;
}

function place() {
  const address = pullAddress(location.href);
  const existing = document.getElementById(BUTTON_ID);
  if (!address) {
    existing?.remove();
    return;
  }
  const header = HEADER_ACTIONS.map((selector) => document.querySelector(selector)).find(Boolean);
  if (existing && existing.dataset.pull === address) {
    // Already in the header, or floating with no header to move to.
    if (header ? header.contains(existing) : existing.classList.contains("redpen-floating")) return;
  }
  existing?.remove();
  const made = button(address);
  if (header) {
    header.prepend(made);
  } else {
    made.classList.add("redpen-floating");
    document.body.append(made);
  }
}

let queued = false;
function placeSoon() {
  if (queued) return;
  queued = true;
  requestAnimationFrame(() => {
    queued = false;
    place();
  });
}

place();
new MutationObserver(placeSoon).observe(document.body, { childList: true, subtree: true });
document.addEventListener("turbo:load", placeSoon);
window.addEventListener("popstate", placeSoon);
