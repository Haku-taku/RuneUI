editing-title = C6 · Native text input acceptance
editing-intro = Atomic TextInput plus a Field/TextArea multiline example. Tab changes focus. F2 reveals or hides passwords without moving focus; F3 cycles the bottom-right input purpose; F4 restores the main password sample.
editing-reveal = Reveal passwords · F2
editing-hide = Hide passwords · F2
editing-purpose = Cycle input purpose · F3
editing-reset = Restore main password · F4
editing-normal = ① Ordinary text · paste here to inspect clipboard
editing-password = ② Password · external model survives reveal
editing-pin = ③ PIN · purpose hint, not digit validation
editing-han = ④ Han-only commits · preedit stays unfiltered
editing-multiline = ⑤ Multiline password · line breaks, scroll and selection
editing-native-purpose = ⑥ Native purpose · F3 cycles without clearing content
editing-placeholder = Type CJK, long text, or paste…
editing-han-placeholder = Compose Han text; Latin commits should be rejected
editing-checklist = Acceptance order:
    1. Compose and commit in the ordinary field; check candidate placement and Tab between ordinary and password fields.
    2. Each password grapheme becomes one bullet, including Han, combining accents and ZWJ emoji. Check selection and arrow geometry.
    3. Press F2 inside a password: retain value, selection and undo; cancel preedit without leaving provisional text.
    4. Revealed password/PIN still block Ctrl+C / Ctrl+X without deleting. Paste and undo remain available.
    5. Double-click selects the entire password. Ctrl+arrows / Backspace / Delete treat it as one word.
    6. Type, wheel and drag beyond the multiline field. The Han filter checks only committed text, not preedit.
editing-warning = Use test data, not real passwords. Logs exclude input text. Native purpose is a keyboard/IME hint and may not visibly change a desktop input method.
