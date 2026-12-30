// The search over all pages of the documentation. The build puts their sections
// in, and a page loads the file when somebody opens the search (docs.js).
const sections = {{sections}}.split("\n").map((line) => {
  const [address, page, name, text] = line.split("\t");
  return { address, page, name, text, low: [page, name, text].map((part) => part.toLowerCase()) };
});

const dialog = document.querySelector("dialog");
const field = dialog.querySelector("input");
const list = dialog.querySelector("ol");
const status = dialog.querySelector("p");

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
  list.replaceChildren(...found.slice(0, 12).map(({ section }) => entry(section, marks)));
  status.textContent = !phrase ? "" : !found.length ? "Nothing found."
    : found.length > 12 ? `The best 12 of ${found.length}` : `${found.length} found`;
}

// One line of the list: the section's name, its page, and the words around the
// first of the marks.
function entry({ address, page, name, text }, marks) {
  const marked = (tag, text) => {
    const element = document.createElement(tag);
    element.append(...text.split(marks).map((part, at) => {
      if (at % 2 === 0) return part;
      const mark = document.createElement("mark");
      mark.textContent = part;
      return mark;
    }));
    return element;
  };
  const at = text.search(marks);
  const from = at > 70 ? text.indexOf(" ", at - 50) + 1 : 0;
  const link = document.createElement("a");
  link.href = new URL(`../${address}`, import.meta.url);
  link.append(
    marked("b", name || page),
    name ? ` ${page}` : "",
    marked("span", (from ? "… " : "") + text.slice(from, from + 260)),
  );
  const item = document.createElement("li");
  item.append(link);
  return item;
}

field.addEventListener("input", find);
list.addEventListener("click", (event) => event.metaKey || event.ctrlKey || dialog.close());
dialog.addEventListener("click", (event) => event.target === dialog && dialog.close());
dialog.addEventListener("keydown", (event) => {
  const stops = [field, ...list.querySelectorAll("a")];
  const at = stops.indexOf(document.activeElement);
  const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
  if (step) {
    event.preventDefault();
    stops[(at + step + stops.length) % stops.length].focus();
  } else if (event.key === "Enter" && at === 0) {
    event.preventDefault();
    stops[1]?.click();
  }
});
find();
