// The buttons that copy, on the front page and in the documentation.
//
// A click copies what the source gives, a text or the promise of one. Safari
// lets a page write to the clipboard only during the click, so the writing of
// a promised text starts before the text is there.
function copies(button, source) {
  const label = button.textContent;
  // For a reader who hears the page.
  const said = document.getElementById("said");
  let timer;
  button.addEventListener("click", async () => {
    let result = "Copied";
    try {
      const text = source();
      await (typeof text === "string"
        ? navigator.clipboard.writeText(text)
        : navigator.clipboard.write([new ClipboardItem({
            "text/plain": text.then((text) => new Blob([text], { type: "text/plain" })),
          })]));
    } catch {
      result = "Couldn’t copy";
    }
    button.textContent = said.textContent = result;
    clearTimeout(timer);
    timer = setTimeout(() => {
      button.textContent = label;
      said.textContent = "";
    }, 1600);
  });
}

// Every block of code that has a button. From a terminal only the commands: no
// prompt and no output, and no comment either, which zsh would take for a part
// of the command.
for (const button of document.querySelectorAll(".code .copy")) {
  copies(button, () => {
    const code = button.parentNode.querySelector("pre").cloneNode(true);
    for (const part of code.querySelectorAll(".p, .o, .run .c")) part.remove();
    return code.textContent.replace(/[ \t]+$/gm, "").trim();
  });
}
