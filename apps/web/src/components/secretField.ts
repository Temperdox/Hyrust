/// For a field holding a key that is not a login. `type="password"` makes
/// password managers treat the row as a sign-in form and draw their
/// autofill button over the page (Bitwarden's showed at the window's
/// corner while the settings scrolled). So: a text field whose letters are
/// drawn as dots, marked for each manager as not theirs.
export const SECRET_FIELD = {
  type: "text",
  className: "secret-field",
  autoComplete: "off",
  "data-bwignore": "true",
  "data-1p-ignore": "true",
  "data-lpignore": "true",
  "data-form-type": "other",
} as const;
