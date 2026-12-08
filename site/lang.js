// Language preference for the project page.
// Static pages only: no redirects, no cookies, no analytics. The browser's
// language is used only to show an optional hint. The visitor's choice is
// stored in localStorage under "sheeps-lang" and suppresses the hint.
(function () {
  var KEY = "sheeps-lang";
  var page = document.documentElement.lang;

  function read() {
    try {
      return window.localStorage.getItem(KEY);
    } catch (error) {
      return null;
    }
  }

  function write(value) {
    try {
      window.localStorage.setItem(KEY, value);
    } catch (error) {
      // Storage may be blocked; the page still works without persistence.
    }
  }

  var choices = document.querySelectorAll("[data-lang-choice]");
  for (var i = 0; i < choices.length; i++) {
    choices[i].addEventListener("click", function (event) {
      write(event.currentTarget.getAttribute("data-lang-choice"));
    });
  }

  var hint = document.querySelector("[data-lang-hint]");
  if (!hint || read()) return;

  var preferred = (navigator.languages && navigator.languages[0]) || navigator.language || "";
  var suggested = /^pt/i.test(preferred) ? "pt-BR" : /^en/i.test(preferred) ? "en" : null;
  if (!suggested || suggested === page) return;

  hint.hidden = false;
  var dismiss = hint.querySelector("[data-lang-dismiss]");
  if (dismiss) {
    dismiss.addEventListener("click", function () {
      write(page);
      hint.hidden = true;
    });
  }

  var copyButtons = document.querySelectorAll("[data-copy]");
  for (var j = 0; j < copyButtons.length; j++) {
    copyButtons[j].addEventListener("click", function (event) {
      var btn = event.currentTarget;
      var win = btn.closest(".code-window");
      var code = win && win.querySelector("pre code");
      if (!code || !navigator.clipboard || !navigator.clipboard.writeText) return;
      var text = (code.textContent || "").replace(/^\$\s?/gm, "").trim();
      var original = btn.getAttribute("data-copy-label") || btn.textContent;
      btn.setAttribute("data-copy-label", original);
      navigator.clipboard.writeText(text).then(function () {
        btn.textContent = btn.getAttribute("data-copied-label") || "copied";
        window.setTimeout(function () {
          btn.textContent = original;
        }, 1800);
      }).catch(function () {
        // Clipboard permission may be denied; keep original label.
      });
    });
  }
})();
