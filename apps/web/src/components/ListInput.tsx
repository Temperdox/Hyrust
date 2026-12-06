import { useEffect, useState, type InputHTMLAttributes } from "react";

const parse = (s: string) =>
  s
    .split(",")
    .map((t) => t.trim())
    .filter((t, i, a) => t.length > 0 && a.indexOf(t) === i);

/// A text field for a comma separated list. It keeps what was typed (a
/// trailing comma, a space) and hands on the list it reads from it; the
/// text is tidied when the field is left, or when the list changes from
/// outside.
export default function ListInput({
  value,
  onChange,
  ...rest
}: { value: string[]; onChange: (list: string[]) => void } & Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange">) {
  const [text, setText] = useState(() => value.join(", "));
  const key = value.join("\n");
  useEffect(() => {
    setText((t) => (parse(t).join("\n") === key ? t : value.join(", ")));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return (
    <input
      spellCheck={false}
      {...rest}
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        onChange(parse(e.target.value));
      }}
      onBlur={(e) => {
        setText(parse(text).join(", "));
        rest.onBlur?.(e);
      }}
    />
  );
}
