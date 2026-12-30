// What a page of the documentation does beyond standing there to be read: its
// code and its text can be copied, all pages can be searched, and the list of
// its sections marks the one in view.
const $ = (selector, within = document) => within.querySelector(selector);
const $$ = (selector, within = document) => [...within.querySelectorAll(selector)];

const source = async (element) => (await fetch(element.dataset.source)).text();
copies($("#copy"), () => source($("#copy")));

// From a terminal only the commands: no prompt and no output, and no comment
// either, which zsh would take for a part of the command.
for (const button of $$(".code .copy")) {
  copies(button, () => {
    const code = $("pre", button.parentNode).cloneNode(true);
    for (const part of $$(".p, .o, .run .c", code)) part.remove();
    return code.textContent.replace(/[ \t]+$/gm, "").trim();
  });
}

// The search is a file of its own (search.js), loaded when somebody first asks
// for it, because most visits never do.
const dialog = $("dialog");
async function search() {
  dialog.showModal();
  $("input", dialog).select();
  try {
    await import(dialog.dataset.source);
  } catch {
    $("p", dialog).textContent = "The search didn’t load. Reload the page to try again.";
  }
}
$("#search").addEventListener("click", search);
addEventListener("keydown", (event) => {
  const asked = event.metaKey || event.ctrlKey
    ? event.key === "k"
    : event.key === "/" && !event.altKey && !event.target.closest("input");
  if (!asked || dialog.open) return;
  event.preventDefault();
  search();
});

const pages = $("#pages");
pages.addEventListener("click", (event) => event.target.closest("a") && pages.hidePopover?.());

// The section in view is the last one whose heading has come near the top.
const entries = $$("[href^='#']", pages).map((link) => [link, document.getElementById(link.hash.slice(1))]);
let marked;
function mark() {
  const above = entries.filter(([, heading]) => heading.getBoundingClientRect().top < 120);
  const link = above.at(-1)?.[0];
  if (link === marked) return;
  marked?.removeAttribute("aria-current");
  link?.setAttribute("aria-current", "location");
  marked = link;
}
addEventListener("scroll", mark, { passive: true });
mark();
