// The search over all pages of the documentation. The build puts their sections
// in, and a page loads the file when somebody opens the search (docs.js).
const sections = {{sections}}.split("\n").map((line) => {
  const [address, page, name, text] = line.split("\t");
  const low = [page, name.replaceAll("`", ""), text].map((part) => part.toLowerCase());
  return { address, page, name, text, low };
});

const dialog = document.querySelector("dialog");
const field = dialog.querySelector("input");
const status = dialog.querySelector("p");

const element = (tag, ...parts) => {
  const made = document.createElement(tag);
  made.append(...parts);
  return made;
};
const list = element("ol");
dialog.append(list);
document.head.append(element("style", `{{style search.css}}`));

// The sections with the most of the words, the best first. A word in the name
// counts most, and more the less else is in it. One inside another word counts
// least, and words that stand together as they were typed count extra.
function find() {
  const words = (field.value.toLowerCase().match(/\S+/g) ?? [])
    .map((word) => (word.length > 3 ? word.replace(/([^s])s$/, "$1") : word));
  const phrase = words.join(" ");
  const patterns = words.map((word) => word.replace(/[^\w\s]/g, "\\$&"));
  const starts = patterns.map((pattern) => new RegExp(`(^|[^a-z0-9_])${pattern}`));
  const rated = sections.map((section) => {
    const [page, name, text] = section.low;
    const points = words.map((word, at) => {
      const count = (part, start, within) =>
        starts[at].test(part) ? start : part.includes(word) ? within : 0;
      return count(name, 8 + 8 * word.length / name.length, 1) + count(page, 5, 0) + count(text, 2, 1);
    });
    const together = !words[1] ? 0 : name.includes(phrase) ? 12 : text.includes(phrase) ? 6 : 0;
    return {
      section,
      hits: points.filter(Boolean).length,
      points: points.reduce((a, b) => a + b, together),
    };
  });
  const most = Math.max(1, ...rated.map(({ hits }) => hits));
  const found = rated.filter(({ hits }) => hits === most).sort((a, b) => b.points - a.points);
  const marks = new RegExp(`((?:${patterns.join("|")})s?)`, "gi");
  list.replaceChildren(...found.slice(0, 10).map(({ section }) => entry(section, marks)));
  status.textContent = phrase && `${found.length || "Nothing"} found`;
}

// Of a text split at something, every second part is what it was split at.
const second = (tag, parts) => parts.map((part, at) => (at % 2 ? element(tag, part) : part));

// One entry of the list: the section's name, its page, and the words from
// shortly before the first of the marks, or from the start of their sentence.
function entry({ address, page, name, text }, marks) {
  const at = text.search(marks);
  const from = at < 30 ? 0
    : at - text.slice(at - 25, at).replace(/^(.*\. |\S*\s)/, "").length;
  const link = element("a",
    element("b", ...second("code", (name || page).split("`"))), " ",
    element("small", name && page), " ",
    element("span", from ? "… " : "", ...second("strong", text.slice(from, from + 200).split(marks))),
  );
  link.href = new URL(`../${address}`, import.meta.url);
  return element("li", link);
}

field.addEventListener("input", find);
list.addEventListener("click", (event) => event.metaKey || event.ctrlKey || dialog.close());
dialog.addEventListener("click", (event) => event.target === dialog && dialog.close());
dialog.addEventListener("keydown", (event) => {
  const links = [...list.querySelectorAll("a")];
  const focused = document.activeElement;
  // The first entry is marked while the field has the focus, so the arrows go
  // from the field to the second one.
  const stops = [field, ...links.slice(1)];
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (step) {
    event.preventDefault();
    const from = Math.max(0, stops.indexOf(focused));
    const to = (from + step + stops.length) % stops.length;
    stops[to].focus();
    links[to]?.scrollIntoView({ block: "nearest" });
  } else if (event.key === "Enter" && focused === field) {
    event.preventDefault();
    links[0]?.click();
  } else if (list.contains(focused) && /^(.|Backspace)$/.test(event.key)
    && !event.metaKey && !event.ctrlKey) {
    // Typing goes on in the field.
    field.focus();
  }
});
find();
