import { Editor } from '@tiptap/react';
import { describe, expect, it, vi } from 'vitest';
import { composeEditorExtensions, normalizeComposeHtml } from './composeEditorExtensions';

function createEditor(html: string): Editor {
  return new Editor({ element: null, extensions: composeEditorExtensions, content: html });
}

/** Load HTML into the compose schema and read it back, as opening + saving a draft does. */
function roundTrip(html: string): string {
  const editor = createEditor(html);
  const out = editor.getHTML();
  editor.destroy();
  return out;
}

function parse(html: string): HTMLElement {
  return new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html').body;
}

function attrs(el: Element | null): Record<string, string> {
  if (!el) throw new Error('element not found');
  return Object.fromEntries(Array.from(el.attributes).map((a) => [a.name, a.value]));
}

const TABLE =
  '<table width="600" border="1" cellpadding="4" cellspacing="0" bgcolor="#ffffff" align="center" style="border-collapse: collapse;">' +
  '<tbody>' +
  '<tr bgcolor="#eeeeee" style="height: 30px;"><th colspan="2" align="left">Plan</th></tr>' +
  '<tr><td rowspan="2" width="200" valign="top" bgcolor="#f0f0f0" style="padding: 4px; border: 1px solid rgb(204, 204, 204);">Alpha</td><td>Beta</td></tr>' +
  '<tr><td>Gamma</td></tr>' +
  '</tbody></table>';

describe('composeEditorExtensions — tables', () => {
  it('keeps the table structure and its layout attributes', () => {
    const body = parse(roundTrip(TABLE));

    expect(attrs(body.querySelector('table'))).toEqual({
      width: '600',
      border: '1',
      cellpadding: '4',
      cellspacing: '0',
      bgcolor: '#ffffff',
      align: 'center',
      style: 'border-collapse: collapse;',
    });
    expect(body.querySelectorAll('tr')).toHaveLength(3);
    expect(attrs(body.querySelector('tr'))).toEqual({ bgcolor: '#eeeeee', style: 'height: 30px;' });
    expect(attrs(body.querySelector('th'))).toEqual({ colspan: '2', align: 'left' });
    expect(attrs(body.querySelector('td'))).toEqual({
      rowspan: '2',
      width: '200',
      valign: 'top',
      bgcolor: '#f0f0f0',
      style: 'padding: 4px; border: 1px solid rgb(204, 204, 204);',
    });
    expect(body.textContent).toBe('PlanAlphaBetaGamma');
  });

  it('adds no editor-only markup to the table', () => {
    const out = roundTrip('<table><tbody><tr><td>One</td><td>Two</td></tr></tbody></table>');
    expect(out).toBe('<table><tbody><tr><td><p>One</p></td><td><p>Two</p></td></tr></tbody></table>');
  });

  it('keeps the table when text inside a cell is edited', () => {
    const editor = createEditor(TABLE);
    let betaEnd = -1;
    editor.state.doc.descendants((node, pos) => {
      if (node.isText && node.text === 'Beta') betaEnd = pos + node.nodeSize;
    });
    editor.commands.insertContentAt(betaEnd, ' edited');
    const body = parse(editor.getHTML());
    editor.destroy();

    expect(body.querySelectorAll('td')[1].textContent).toBe('Beta edited');
    expect(body.querySelector('table')?.getAttribute('width')).toBe('600');
    expect(body.querySelector('td')?.getAttribute('style')).toBe('padding: 4px; border: 1px solid rgb(204, 204, 204);');
    expect(body.querySelectorAll('tr')).toHaveLength(3);
  });

  it('keeps a table nested in a cell', () => {
    const body = parse(
      roundTrip(
        '<table><tbody><tr><td><table bgcolor="#eeeeee"><tbody><tr><td>Inner</td></tr></tbody></table></td></tr></tbody></table>',
      ),
    );
    expect(body.querySelector('td table')?.getAttribute('bgcolor')).toBe('#eeeeee');
    expect(body.querySelector('td table td')?.textContent).toBe('Inner');
  });
});

describe('composeEditorExtensions — inline styles', () => {
  it('keeps colour, background colour, font size and font family on text', () => {
    const html =
      '<p><span style="color: rgb(255, 0, 0);">red</span> <span style="background-color: rgb(255, 255, 0);">marked</span> ' +
      '<span style="font-size: 18px; font-family: Georgia, serif;">big</span></p>';
    expect(roundTrip(html)).toBe(html);
  });

  it('keeps a styled span together with bold and links', () => {
    const html =
      '<p><a rel="noopener noreferrer" href="https://example.com"><strong><span style="color: rgb(0, 128, 0);">go</span></strong></a></p>';
    const body = parse(roundTrip(html));
    expect(body.querySelector('a strong span, a span strong, strong a span')).not.toBeNull();
    expect(body.querySelector('span')?.getAttribute('style')).toBe('color: rgb(0, 128, 0);');
  });

  it('keeps alignment and other styles on paragraphs and headings', () => {
    const html =
      '<p style="text-align: center;">centred</p><h2 style="text-align: right; line-height: 1.5;">right</h2><p align="right">legacy</p>';
    expect(roundTrip(html)).toBe(html);
  });

  it('keeps styles on lists and quotes', () => {
    const html =
      '<ul style="list-style-type: square;"><li><p>one</p></li></ul><blockquote style="margin-left: 40px;"><p>quoted</p></blockquote>';
    expect(roundTrip(html)).toBe(html);
  });

  it('gives text in nested styled spans the outer and the inner styles', () => {
    expect(
      roundTrip('<p><span style="color: red;">a <span style="font-size: 18px;">b <span>c</span></span></span></p>'),
    ).toBe('<p><span style="color: red;">a </span><span style="color: red; font-size: 18px;">b c</span></p>');
  });

  it('rewrites styles in the normalised form of the CSS object model', () => {
    expect(roundTrip('<p style="text-align:center"><span style="color:#ff0000">x</span></p>')).toBe(
      '<p style="text-align: center;"><span style="color: rgb(255, 0, 0);">x</span></p>',
    );
  });

  it('turns a <font> tag into the equivalent styled span', () => {
    expect(roundTrip('<p><font color="#ff0000" face="georgia, serif" size="4">old</font></p>')).toBe(
      '<p><span style="color: rgb(255, 0, 0); font-family: georgia, serif; font-size: large;">old</span></p>',
    );
  });

  it('keeps the style of a text-only <div> as a paragraph', () => {
    expect(roundTrip('<div style="text-align: center;">centred</div>')).toBe(
      '<p style="text-align: center;">centred</p>',
    );
  });
});

describe('composeEditorExtensions — a draft written in a webmail client', () => {
  it('keeps the table, the alignment and the colours', () => {
    const draft =
      '<div dir="ltr"><div>Hi Alex,</div><div><br></div>' +
      '<div style="text-align:center"><b>Quarterly plan</b></div>' +
      '<table cellspacing="0" cellpadding="0" dir="ltr" border="1" style="table-layout:fixed;font-size:10pt;font-family:Arial;width:0px;border-collapse:collapse;border:none">' +
      '<colgroup><col width="100"><col width="100"></colgroup><tbody>' +
      '<tr style="height:21px"><td style="border:1px solid rgb(204,204,204);background-color:rgb(255,242,204);font-weight:bold">Item</td>' +
      '<td style="border:1px solid rgb(204,204,204);text-align:right">Cost</td></tr>' +
      '<tr style="height:21px"><td style="border:1px solid rgb(204,204,204)">Hosting</td>' +
      '<td style="border:1px solid rgb(204,204,204);text-align:right"><span style="background-color:rgb(255,255,0)">120 EUR</span></td></tr>' +
      '</tbody></table>' +
      '<div><font color="#0000ff">Regards,</font></div><div>Sam (sam@example.com)</div></div>';
    const body = parse(roundTrip(draft));

    const table = body.querySelector('table');
    expect(table?.style.tableLayout).toBe('fixed');
    expect(table?.style.fontSize).toBe('10pt');
    expect(table?.style.fontFamily).toBe('Arial');
    expect(table?.style.borderCollapse).toBe('collapse');
    expect(table?.getAttribute('border')).toBe('1');
    expect(table?.getAttribute('cellpadding')).toBe('0');
    expect(body.querySelectorAll('tr')).toHaveLength(2);
    expect(body.querySelector('tr')?.style.height).toBe('21px');
    expect(Array.from(body.querySelectorAll('colgroup > col')).map((col) => col.getAttribute('width'))).toEqual([
      '100',
      '100',
    ]);
    const cells = body.querySelectorAll('td');
    expect(cells).toHaveLength(4);
    expect(cells[0].style.border).toBe('1px solid rgb(204, 204, 204)');
    expect(cells[0].style.backgroundColor).toBe('rgb(255, 242, 204)');
    expect(cells[0].style.fontWeight).toBe('bold');
    expect(cells[1].style.textAlign).toBe('right');
    expect(cells[3].querySelector('span')?.style.backgroundColor).toBe('rgb(255, 255, 0)');
    expect(cells[3].textContent).toBe('120 EUR');
    const heading = body.querySelector('p[style] strong');
    expect(heading?.textContent).toBe('Quarterly plan');
    expect(heading?.closest('p')?.style.textAlign).toBe('center');
    const regards = Array.from(body.querySelectorAll('span')).find((span) => span.textContent === 'Regards,');
    expect(regards?.style.color).toBe('rgb(0, 0, 255)');
    expect(body.firstElementChild?.outerHTML).toBe('<p>Hi Alex,</p>');
  });
});

const SECTIONED_TABLE =
  '<table width="300"><caption style="caption-side: bottom;" align="left">Totals</caption>' +
  '<colgroup><col width="80"><col span="2" style="width: 110px;"></colgroup>' +
  '<thead><tr><th>Item</th><th>Net</th><th>Gross</th></tr></thead>' +
  '<tbody><tr><td>Hosting</td><td>100</td><td>121</td></tr><tr><td>Domain</td><td>10</td><td>12</td></tr></tbody>' +
  '<tfoot><tr><td>Sum</td><td>110</td><td>133</td></tr></tfoot></table>';

function rowTexts(section: Element | null): string[] {
  if (!section) throw new Error('section not found');
  return Array.from(section.querySelectorAll('tr')).map((row) => row.textContent ?? '');
}

describe('composeEditorExtensions — table sections, caption and column widths', () => {
  it('keeps thead, tbody and tfoot with their rows', () => {
    const table = parse(roundTrip(SECTIONED_TABLE)).querySelector('table');

    expect(Array.from(table?.children ?? []).map((el) => el.tagName)).toEqual([
      'CAPTION',
      'COLGROUP',
      'THEAD',
      'TBODY',
      'TFOOT',
    ]);
    expect(rowTexts(table?.querySelector('thead') ?? null)).toEqual(['ItemNetGross']);
    expect(rowTexts(table?.querySelector('tbody') ?? null)).toEqual(['Hosting100121', 'Domain1012']);
    expect(rowTexts(table?.querySelector('tfoot') ?? null)).toEqual(['Sum110133']);
    expect(table?.querySelector('thead th')?.textContent).toBe('Item');
  });

  it('keeps the caption with its text, style and alignment', () => {
    const caption = parse(roundTrip(SECTIONED_TABLE)).querySelector('caption');
    expect(caption?.textContent).toBe('Totals');
    expect(attrs(caption)).toEqual({ style: 'caption-side: bottom;', align: 'left' });
  });

  it('keeps the column widths of colgroup', () => {
    const cols = parse(roundTrip(SECTIONED_TABLE)).querySelectorAll('colgroup > col');
    expect(Array.from(cols).map(attrs)).toEqual([{ width: '80' }, { span: '2', style: 'width: 110px;' }]);
  });

  it('keeps sections, caption and widths when text inside a cell is edited', () => {
    const editor = createEditor(SECTIONED_TABLE);
    let end = -1;
    editor.state.doc.descendants((node, pos) => {
      if (node.isText && node.text === 'Hosting') end = pos + node.nodeSize;
    });
    editor.commands.insertContentAt(end, ' plan');
    const table = parse(editor.getHTML()).querySelector('table');
    editor.destroy();

    expect(rowTexts(table?.querySelector('tbody') ?? null)).toEqual(['Hosting plan100121', 'Domain1012']);
    expect(rowTexts(table?.querySelector('thead') ?? null)).toEqual(['ItemNetGross']);
    expect(rowTexts(table?.querySelector('tfoot') ?? null)).toEqual(['Sum110133']);
    expect(table?.querySelector('caption')?.textContent).toBe('Totals');
    expect(table?.querySelectorAll('colgroup > col')).toHaveLength(2);
    expect(table?.getAttribute('width')).toBe('300');
  });

  it('puts the footer after the body even when the source has it first', () => {
    const table = parse(
      roundTrip(
        '<table><thead><tr><th>H</th></tr></thead><tfoot><tr><td>F</td></tr></tfoot><tbody><tr><td>B</td></tr></tbody></table>',
      ),
    ).querySelector('table');
    expect(Array.from(table?.children ?? []).map((el) => el.tagName)).toEqual(['THEAD', 'TBODY', 'TFOOT']);
  });

  it('writes a table that is all header rows without an empty tbody', () => {
    expect(roundTrip('<table><thead><tr><th>Only</th></tr></thead></table>')).toBe(
      '<table><thead><tr><th><p>Only</p></th></tr></thead></table>',
    );
  });

  it('reduces markup inside a caption to its text', () => {
    const caption = parse(
      roundTrip('<table><caption><b>Q3</b> totals</caption><tbody><tr><td>x</td></tr></tbody></table>'),
    ).querySelector('caption');
    expect(caption?.innerHTML).toBe('Q3 totals');
  });

  it('drops a colgroup that no longer describes the columns', () => {
    const editor = createEditor(SECTIONED_TABLE);
    let inCell = -1;
    editor.state.doc.descendants((node, pos) => {
      if (node.isText && node.text === 'Hosting') inCell = pos;
    });
    editor.commands.setTextSelection(inCell);
    expect(editor.commands.addColumnAfter()).toBe(true);
    const table = parse(editor.getHTML()).querySelector('table');
    editor.destroy();

    expect(table?.querySelectorAll('thead th')).toHaveLength(4);
    expect(table?.querySelector('colgroup')).toBeNull();
    expect(table?.querySelector('caption')?.textContent).toBe('Totals');
  });

  it('shows the caption in the editor, above the rows and not editable', () => {
    const editor = new Editor({
      element: document.createElement('div'),
      extensions: composeEditorExtensions,
      content: SECTIONED_TABLE,
    });
    const caption = editor.view.dom.querySelector('table > caption');
    const text = caption?.textContent;
    const editable = caption?.getAttribute('contenteditable');
    const headerCells = editor.view.dom.querySelectorAll('table th').length;
    editor.destroy();

    expect(text).toBe('Totals');
    expect(editable).toBe('false');
    expect(headerCells).toBe(3);
  });
});

describe('composeEditorExtensions — legacy inline and block tags', () => {
  it('keeps subscript, superscript and small text', () => {
    const html = '<p>H<sub>2</sub>O x<sup>2</sup> <small>fine print</small></p>';
    expect(roundTrip(html)).toBe(html);
  });

  it('keeps them together with other formatting', () => {
    const body = parse(roundTrip('<p><b>E = mc<sup>2</sup></b> <span style="color: red;"><sub>low</sub></span></p>'));
    expect(body.querySelector('strong sup, sup strong')?.textContent).toBe('2');
    expect(body.querySelector('sub')?.textContent).toBe('low');
    expect(body.querySelector('span')?.getAttribute('style')).toBe('color: red;');
  });

  it('keeps <center> around its text, as a centred block', () => {
    expect(roundTrip('<center>mid</center><p>after</p>')).toBe('<center><p>mid</p></center><p>after</p>');
  });

  it('keeps <center> around a table', () => {
    const body = parse(roundTrip('<center><table><tbody><tr><td>Cell</td></tr></tbody></table></center>'));
    expect(body.querySelector('center > table td')?.textContent).toBe('Cell');
  });
});

describe('composeEditorExtensions — known limits', () => {
  it('drops the attributes of thead, tbody and tfoot themselves', () => {
    const body = parse(
      roundTrip('<table><thead bgcolor="#eeeeee" style="color: red;"><tr><th>H</th></tr></thead></table>'),
    );
    expect(attrs(body.querySelector('thead'))).toEqual({});
  });

  it('drops the wrapper of a <div> that holds other blocks', () => {
    expect(roundTrip('<div style="padding: 8px"><p>one</p><p>two</p></div>')).toBe('<p>one</p><p>two</p>');
  });
});

describe('composeEditorExtensions — signature block', () => {
  it('keeps the signature container through a round trip', () => {
    const html =
      '<p>Hello</p><p></p><div data-emailops-signature=""><p>Ana <strong>Lopez</strong></p><p>Example Ltd</p></div>';
    expect(roundTrip(html)).toBe(html);
  });

  it('keeps a signature whose content is bare text', () => {
    const body = parse(roundTrip('<p>Hi</p><div data-emailops-signature="">Ana</div>'));
    expect(body.querySelector('[data-emailops-signature]')?.textContent).toBe('Ana');
  });

  it('keeps a pasted logo in the signature', () => {
    const body = parse(
      roundTrip('<div data-emailops-signature=""><p><img src="data:image/png;base64,AAAA" alt="logo"></p></div>'),
    );
    expect(body.querySelector('[data-emailops-signature] img')?.getAttribute('src')).toBe('data:image/png;base64,AAAA');
  });
});

describe('composeEditorExtensions — font family', () => {
  /** Select the whole document, set the font and read the HTML back. */
  function withFont(html: string, font: string): string {
    const editor = createEditor(html);
    editor.chain().selectAll().setFontFamily(font).run();
    const out = editor.getHTML();
    editor.destroy();
    return out;
  }

  it('wraps the selected text in the chosen font', () => {
    const span = parse(withFont('<p>Hello</p>', 'Georgia, serif')).querySelector('span');
    expect(span?.style.fontFamily).toBe('Georgia, serif');
    expect(span?.textContent).toBe('Hello');
  });

  it('replaces the font a webmail draft carried and keeps its other styles', () => {
    const html = '<p><span style="color: red; font-family: Arial">Hello</span></p>';
    const span = parse(withFont(html, 'Georgia, serif')).querySelector('span');
    expect(span?.getAttribute('style')?.match(/font-family/g)).toHaveLength(1);
    expect(span?.style.fontFamily).toBe('Georgia, serif');
    expect(span?.style.color).toBe('red');
  });

  it('keeps the chosen font through a round trip', () => {
    const html = withFont('<p>Hello</p>', "'Times New Roman', Times, serif");
    expect(roundTrip(html)).toBe(html);
  });

  it('goes back to the default font', () => {
    const editor = createEditor('<p><span style="font-family: Georgia, serif">Hello</span></p>');
    editor.chain().selectAll().unsetFontFamily().run();
    expect(editor.getHTML()).toBe('<p>Hello</p>');
    editor.destroy();
  });
});

describe('composeEditorExtensions — pasted colours', () => {
  /** Paste `html` into an empty composer, as a clipboard paste does, and read the HTML back. */
  function paste(html: string): string {
    const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
    // jsdom has no ClipboardEvent, which ProseMirror would create by default.
    editor.view.pasteHTML(html, new Event('paste') as ClipboardEvent);
    const out = editor.getHTML();
    editor.destroy();
    return out;
  }

  it('drops the white text colour a dark-themed app puts on a copied list', () => {
    // The shape a dark-themed note app puts on the clipboard: its theme's text
    // colour serialised onto the list. On the composer's dark surface it looks
    // like any other text; on a recipient's white page it is invisible.
    const list = parse(
      paste(
        '<ul style="color: rgb(255, 255, 255); font-style: normal; text-indent: 0px;"><li><p>first point</p></li></ul>',
      ),
    ).querySelector('ul');

    expect(list?.style.color).toBe('');
    expect(list?.style.fontStyle).toBe('normal');
    expect(list?.textContent).toBe('first point');
  });

  it('keeps a colour that reads on the page', () => {
    const span = parse(paste('<p><span style="color: rgb(220, 38, 38);">warning</span></p>')).querySelector('span');
    expect(span?.style.color).toBe('rgb(220, 38, 38)');
  });
});

describe('composeEditorExtensions — text colour', () => {
  it('sets the colour of the selected text and keeps its font', () => {
    const editor = createEditor('<p><span style="font-family: Georgia, serif">Hello</span></p>');
    editor.chain().selectAll().setColor('rgb(220, 38, 38)').run();
    const span = parse(editor.getHTML()).querySelector('span');
    expect(span?.style.color).toBe('rgb(220, 38, 38)');
    expect(span?.style.fontFamily).toBe('Georgia, serif');
    editor.destroy();
  });

  it('replaces the colour a webmail draft carried', () => {
    const editor = createEditor('<p><span style="color: red; font-size: 18px">Hello</span></p>');
    editor.chain().selectAll().setColor('rgb(37, 99, 235)').run();
    const span = parse(editor.getHTML()).querySelector('span');
    expect(span?.getAttribute('style')?.match(/(^|;\s*)color/g)).toHaveLength(1);
    expect(span?.style.color).toBe('rgb(37, 99, 235)');
    expect(span?.style.fontSize).toBe('18px');
    editor.destroy();
  });

  it('goes back to the default colour', () => {
    const editor = createEditor('<p><span style="color: red">Hello</span></p>');
    editor.chain().selectAll().unsetColor().run();
    expect(editor.getHTML()).toBe('<p>Hello</p>');
    editor.destroy();
  });
});

describe('composeEditorExtensions — font size', () => {
  it('sets the size of the selected text and keeps its font', () => {
    const editor = createEditor('<p><span style="font-family: Georgia, serif">Hello</span></p>');
    editor.chain().selectAll().setFontSize('18px').run();
    const span = parse(editor.getHTML()).querySelector('span');
    expect(span?.style.fontSize).toBe('18px');
    expect(span?.style.fontFamily).toBe('Georgia, serif');
    editor.destroy();
  });

  it('replaces the size a webmail draft carried', () => {
    const editor = createEditor('<p><span style="font-size: 10pt; color: red">Hello</span></p>');
    editor.chain().selectAll().setFontSize('24px').run();
    const span = parse(editor.getHTML()).querySelector('span');
    expect(span?.getAttribute('style')?.match(/font-size/g)).toHaveLength(1);
    expect(span?.style.fontSize).toBe('24px');
    expect(span?.style.color).toBe('red');
    editor.destroy();
  });

  it('goes back to the default size', () => {
    const editor = createEditor('<p><span style="font-size: 18px">Hello</span></p>');
    editor.chain().selectAll().unsetFontSize().run();
    expect(editor.getHTML()).toBe('<p>Hello</p>');
    editor.destroy();
  });
});

describe('composeEditorExtensions — clear formatting', () => {
  /** Select the first occurrence of `text`. */
  function select(editor: Editor, text: string) {
    let from = -1;
    editor.state.doc.descendants((node, pos) => {
      if (from === -1 && node.isText && node.text?.includes(text)) from = pos + node.text.indexOf(text);
    });
    editor.commands.setTextSelection({ from, to: from + text.length });
  }

  /** Clear the formatting of `text`, or of the whole document. */
  function cleared(html: string, text?: string): string {
    const editor = createEditor(html);
    if (text) select(editor, text);
    else editor.commands.selectAll();
    editor.commands.clearFormatting();
    const out = editor.getHTML();
    editor.destroy();
    return out;
  }

  it('removes the bold, italic, underline, strikethrough, font, size and colour of the selected text', () => {
    const html =
      '<p><strong><em><u><s><span style="font-family: Georgia; font-size: 18px; color: red">Hello</span></s></u></em></strong></p>';
    expect(cleared(html)).toBe('<p>Hello</p>');
  });

  it('leaves the text outside the selection as it is', () => {
    expect(cleared('<p><strong>keep</strong> <strong>clear</strong></p>', 'clear')).toBe(
      '<p><strong>keep</strong> clear</p>',
    );
  });

  it('keeps links', () => {
    const link = parse(cleared('<p><a href="https://example.com"><strong>site</strong></a></p>')).querySelector('a');
    expect(link?.getAttribute('href')).toBe('https://example.com');
    expect(link?.innerHTML).toBe('site');
  });

  it('turns a heading into a paragraph without its style or alignment', () => {
    expect(cleared('<h2 style="color: red" align="center">Title</h2>')).toBe('<p>Title</p>');
  });

  it('drops the style of the list the selection sits in and keeps the list', () => {
    const html =
      '<ul style="color: rgb(220, 38, 38); font-family: Georgia"><li style="color: blue"><p>one</p></li></ul>';
    expect(cleared(html)).toBe('<ul><li><p>one</p></li></ul>');
  });

  it('keeps the background and style of a table cell', () => {
    const html =
      '<table><tbody><tr><td bgcolor="#eeeeee" style="padding: 4px"><p><strong>cell</strong></p></td></tr></tbody></table>';
    const cell = parse(cleared(html)).querySelector('td');
    expect(cell?.getAttribute('bgcolor')).toBe('#eeeeee');
    expect(cell?.style.padding).toBe('4px');
    expect(cell?.innerHTML).toBe('<p>cell</p>');
  });

  it('with nothing selected, makes the text typed next plain', () => {
    const editor = createEditor('<p><strong>bold</strong></p>');
    editor.commands.setTextSelection(5); // the end of "bold"
    editor.commands.clearFormatting();
    editor.commands.insertContent('x');
    expect(editor.getHTML()).toBe('<p><strong>bold</strong>x</p>');
    editor.destroy();
  });
});

describe('composeEditorExtensions — security hardening', () => {
  it('strips target from links while preserving remote image srcs and CSS in getHTML()', () => {
    const html = roundTrip(
      '<p style="background-image: url(https://cdn.example/bg.png);"><a href="https://example.com" target="_blank">link</a>' +
        '<img src="https://cdn.example/logo.png" alt="Logo">' +
        '<img src="data:image/png;base64,AAAA" alt="inline">' +
        '<img src="cid:logo@example" alt="cid"></p>',
    );
    const body = parse(html);
    expect(body.querySelector('a')?.getAttribute('target')).toBeNull();
    const imgs = Array.from(body.querySelectorAll('img'));
    expect(imgs.map((el) => el.getAttribute('src'))).toEqual([
      'https://cdn.example/logo.png',
      'data:image/png;base64,AAAA',
      'cid:logo@example',
    ]);
    expect(html).toContain('cdn.example/bg.png');
  });

  it('blocks remote image fetches in the live editor DOM via a placeholder NodeView', () => {
    const mount = document.createElement('div');
    const editor = new Editor({
      element: mount,
      extensions: composeEditorExtensions,
      content:
        '<p><img src="https://tracker.example/pixel.gif" alt="pixel">' +
        '<img src="data:image/png;base64,AAAA" alt="inline" width="150" height="40">' +
        '<img src="cid:logo@example" alt="cid"></p>',
    });
    const domImgs = Array.from(mount.querySelectorAll<HTMLImageElement>('img:not(.ProseMirror-separator)'));
    expect(domImgs.map((el) => el.getAttribute('src'))).toEqual(['data:image/png;base64,AAAA', 'cid:logo@example']);
    expect(domImgs[0].getAttribute('width')).toBe('150');
    expect(domImgs[0].getAttribute('height')).toBe('40');
    const placeholder = mount.querySelector('[data-remote-image-placeholder="true"]');
    expect(placeholder).not.toBeNull();
    expect(placeholder?.textContent).toBe('pixel');
    // Underlying serialized HTML still preserves the original remote src.
    expect(editor.getHTML()).toContain('https://tracker.example/pixel.gif');
    editor.destroy();
  });
});

describe('composeEditorExtensions — indentation', () => {
  function edit(html: string, run: (editor: Editor) => void): string {
    const editor = createEditor(html);
    editor.commands.setTextSelection(2);
    run(editor);
    const out = editor.getHTML();
    editor.destroy();
    return out;
  }

  it('indents a paragraph by one step', () => {
    expect(edit('<p>Hello</p>', (e) => e.commands.indent())).toBe('<p style="margin-left: 40px;">Hello</p>');
  });

  it('indents further on each step', () => {
    const out = edit('<p>Hello</p>', (e) => {
      e.commands.indent();
      e.commands.indent();
    });
    expect(out).toBe('<p style="margin-left: 80px;">Hello</p>');
  });

  it('outdents back to no indentation', () => {
    expect(edit('<p style="margin-left: 40px">Hello</p>', (e) => e.commands.outdent())).toBe('<p>Hello</p>');
  });

  it('does nothing when outdenting text that has no indentation', () => {
    const editor = createEditor('<p>Hello</p>');
    editor.commands.setTextSelection(2);
    expect(editor.commands.outdent()).toBe(false);
    expect(editor.getHTML()).toBe('<p>Hello</p>');
    editor.destroy();
  });

  it('keeps the paragraph’s other styles', () => {
    expect(edit('<p style="text-align: center">Hello</p>', (e) => e.commands.indent())).toBe(
      '<p style="text-align: center; margin-left: 40px;">Hello</p>',
    );
  });

  it('indents every paragraph the selection touches', () => {
    const editor = createEditor('<p>One</p><p>Two</p>');
    editor.commands.setTextSelection({ from: 2, to: 8 });
    editor.commands.indent();
    expect(editor.getHTML()).toBe('<p style="margin-left: 40px;">One</p><p style="margin-left: 40px;">Two</p>');
    editor.destroy();
  });

  it('reads a margin written in other units as its pixels', () => {
    // 0.5in is 48px; 2em is 32px at the 16px body size.
    expect(edit('<p style="margin-left: 0.5in">Hello</p>', (e) => e.commands.outdent())).toBe(
      '<p style="margin-left: 8px;">Hello</p>',
    );
    expect(edit('<p style="margin-left: 2em">Hello</p>', (e) => e.commands.indent())).toBe(
      '<p style="margin-left: 72px;">Hello</p>',
    );
  });

  it('leaves the list items of a mixed selection without a margin', () => {
    const editor = createEditor('<p>A</p><ul><li><p>B</p></li></ul>');
    editor.commands.setTextSelection({ from: 2, to: 8 });
    editor.commands.indent();
    expect(editor.getHTML()).toBe('<p style="margin-left: 40px;">A</p><ul><li><p>B</p></li></ul>');
    editor.destroy();
  });

  it('nests a list item under the one above instead of adding a margin', () => {
    const editor = createEditor('<ul><li><p>One</p></li><li><p>Two</p></li></ul>');
    editor.commands.setTextSelection(10);
    editor.commands.indent();
    expect(editor.getHTML()).toBe('<ul><li><p>One</p><ul><li><p>Two</p></li></ul></li></ul>');
    editor.destroy();
  });
});

describe('composeEditorExtensions — linked images and HTML signatures (#405, #406)', () => {
  const PNG_A = 'data:image/png;base64,AAAA';
  const PNG_B = 'data:image/png;base64,BBBB';
  const PNG_C = 'data:image/png;base64,CCCC';

  it('preserves HTTPS links, sizes, alt and layout for three linked icons in a table row (#406)', () => {
    const fixture =
      '<table><tbody><tr>' +
      `<td><a href="https://example.com/one"><img src="${PNG_A}" width="24" height="24" alt="One"></a></td>` +
      `<td><a href="https://example.com/two"><img src="${PNG_B}" width="24" height="24" alt="Two"></a></td>` +
      `<td><a href="https://example.com/three"><img src="${PNG_C}" width="24" height="24" alt="Three"></a></td>` +
      '</tr></tbody></table>' +
      '<p><a href="https://example.com/site">Visit site</a></p>';

    const body = parse(roundTrip(fixture));
    const links = Array.from(body.querySelectorAll('td a'));
    expect(links.map((a) => a.getAttribute('href'))).toEqual([
      'https://example.com/one',
      'https://example.com/two',
      'https://example.com/three',
    ]);
    const imgs = Array.from(body.querySelectorAll('td a img'));
    expect(imgs).toHaveLength(3);
    expect(
      imgs.map((img) => [
        img.getAttribute('src'),
        img.getAttribute('width'),
        img.getAttribute('height'),
        img.getAttribute('alt'),
      ]),
    ).toEqual([
      [PNG_A, '24', '24', 'One'],
      [PNG_B, '24', '24', 'Two'],
      [PNG_C, '24', '24', 'Three'],
    ]);
    expect(body.querySelectorAll('tr')).toHaveLength(1);
    expect(body.querySelector(':scope > p a')?.getAttribute('href')).toBe('https://example.com/site');
  });

  it('keeps multiple inline linked images side by side in one paragraph with no Tailwind class leakage', () => {
    const html =
      `<p><a href="https://example.com/a"><img src="${PNG_A}" width="20" height="20" alt="A" style="border-radius: 4px"></a> ` +
      `<a href="https://example.com/b"><img src="${PNG_B}" width="20" height="20" alt="B"></a></p>`;
    const out = roundTrip(html);
    const body = parse(out);
    expect(body.querySelectorAll('p')).toHaveLength(1);
    const imgs = Array.from(body.querySelectorAll<HTMLImageElement>('p a img'));
    expect(imgs).toHaveLength(2);
    expect(imgs[0].getAttribute('class')).toBeNull();
    expect(imgs[0].style.borderRadius).toBe('4px');
    expect(imgs[0].closest('a')?.getAttribute('href')).toBe('https://example.com/a');
    expect(imgs[1].closest('a')?.getAttribute('href')).toBe('https://example.com/b');
  });

  it('keeps link inline styles and horizontal rule styles through a round trip', () => {
    const html =
      '<p dir="rtl"><a href="https://example.com" style="color: rgb(37, 99, 235); text-decoration: none;">Site</a></p>' +
      '<p><strong style="font-size: 16px; color: #0a4b8c;">Ana Example</strong></p>' +
      '<hr width="50%" size="1" color="#cccccc" align="left" style="border-top: 1px solid rgb(204, 204, 204);">' +
      '<pre style="background-color: rgb(243, 244, 246);">code</pre>';
    const body = parse(roundTrip(html));
    expect(body.querySelector('p')?.getAttribute('dir')).toBe('rtl');
    expect(body.querySelector('a')?.getAttribute('style')).toBe('color: rgb(37, 99, 235); text-decoration: none;');
    const styledStrong = body.querySelector<HTMLElement>('strong');
    expect(styledStrong?.getAttribute('style')).toContain('font-size: 16px');
    expect(styledStrong?.getAttribute('style')).toContain('rgb(10, 75, 140)');
    expect(body.querySelector('hr')?.getAttribute('style')).toBe('border-top: 1px solid rgb(204, 204, 204);');
    expect(body.querySelector('hr')?.getAttribute('width')).toBe('50%');
    expect(body.querySelector('pre')?.getAttribute('style')).toBe('background-color: rgb(243, 244, 246);');

    const rtlCell = parse(roundTrip('<table><tbody><tr><td dir="rtl">Shalom</td></tr></tbody></table>')).querySelector(
      'td',
    );
    expect(rtlCell?.getAttribute('dir')).toBe('rtl');
  });

  it('lets toolbar color and font-size override styles on bold/italic marks (N2)', () => {
    const editor = createEditor('<p><strong style="color: rgb(10, 75, 140); font-size: 16px;">Ana</strong></p>');
    editor.chain().selectAll().setColor('rgb(220, 38, 38)').run();
    const out = parse(editor.getHTML());
    const strong = out.querySelector<HTMLElement>('strong');
    const span = out.querySelector<HTMLElement>('span');
    expect(strong?.style.color).toBe('');
    expect(strong?.style.fontSize).toBe('16px');
    expect(span?.style.color).toBe('rgb(220, 38, 38)');
    editor.destroy();
  });

  it('blocks SVG data URLs and unsafe live styles inside the live Image NodeView', () => {
    const mount = document.createElement('div');
    const editor = new Editor({
      element: mount,
      extensions: composeEditorExtensions,
      content:
        '<p><img src="data:image/svg+xml;base64,PHN2Zy8+" alt="svg">' +
        `<img src="${PNG_A}" alt="logo" height="32" style="border-radius: 4px; background-image: url(https://tracker.example/p.png); position: fixed"></p>`,
    });
    const domImgs = Array.from(mount.querySelectorAll<HTMLImageElement>('img:not(.ProseMirror-separator)'));
    expect(domImgs).toHaveLength(1);
    expect(domImgs[0].getAttribute('src')).toBe(PNG_A);
    expect(domImgs[0].style.borderRadius).toBe('4px');
    expect(domImgs[0].style.backgroundImage).toBe('');
    expect(domImgs[0].style.position).toBe('');
    expect(domImgs[0].className).toContain('h-auto');
    expect(domImgs[0].className).toContain('inline-block');
    const placeholder = mount.querySelector('[data-remote-image-placeholder="true"]');
    expect(placeholder).not.toBeNull();
    expect(placeholder?.getAttribute('contenteditable')).toBe('false');
    editor.destroy();
  });

  it('strips remote CSS url() declarations on paste so live editor DOM never fetches trackers', () => {
    const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
    editor.view.pasteHTML(
      '<p><a href="https://example.com" style="color: rgb(37, 99, 235); background-image: url(https://tracker.example/p.png)">Hi</a></p>',
      new Event('paste') as ClipboardEvent,
    );
    const link = parse(editor.getHTML()).querySelector('a');
    expect(link?.getAttribute('style')).toContain('color');
    expect(link?.getAttribute('style')).not.toContain('tracker.example');
    editor.destroy();
  });

  it('drops WebKit computed-style clipboard noise on paste while keeping email layout styles and text-decoration', () => {
    const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
    editor.view.pasteHTML(
      '<table><tbody><tr>' +
        '<td style="vertical-align: middle; padding: 0px 14px 0px 0px; -webkit-text-stroke-width: 0px; orphans: 2; widows: 2; cursor: pointer; filter: none; font-variant-caps: normal; word-spacing: 0px">' +
        `<a href="https://example.com" style="color: rgb(31, 32, 33); text-decoration-line: none; text-decoration-style: initial; text-decoration-thickness: initial; outline: none; display: none">` +
        `<img src="${PNG_A}" width="60" height="60" alt="Acme" style="display: block; width: 60px; height: 60px; border-radius: 13px; outline: none">` +
        '</a></td></tr></tbody></table>',
      new Event('paste') as ClipboardEvent,
    );
    const html = editor.getHTML();
    for (const noisy of [
      '-webkit-text-stroke-width',
      'orphans',
      'widows',
      'cursor',
      'filter',
      'font-variant-caps',
      'word-spacing',
      'outline',
      'text-decoration-line',
      'text-decoration-style',
      'text-decoration-thickness',
      'display: none',
    ]) {
      expect(html).not.toContain(noisy);
    }
    const root = parse(html);
    const link = root.querySelector('a');
    const img = root.querySelector('img');
    expect(link?.getAttribute('href')).toBe('https://example.com');
    expect(link?.getAttribute('style')).toContain('text-decoration: none');
    expect(img?.getAttribute('style')).toContain('border-radius: 13px');
    expect(img?.getAttribute('style')).toContain('display: block');
    editor.destroy();
  });

  it('preserves orphan <td>/<tr> table fragments, styled <a> links, and plain brand domains on HTML paste', () => {
    const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
    const orphanCells =
      '<meta charset="utf-8"><!--StartFragment-->' +
      `<td valign="middle" style="vertical-align: middle; padding: 0px 14px 0px 0px"><a href="https://acme.example/" style="text-decoration: none"><img src="${PNG_A}" width="60" height="60" alt="Acme"></a></td>` +
      '<td width="2" bgcolor="#f3a85c" style="width: 2px; background-color: rgb(243, 168, 92)"><div>&nbsp;</div></td>' +
      '<td valign="middle" style="vertical-align: middle; padding: 0px 0px 0px 14px">' +
      '<div style="color: rgb(31, 32, 33)">Alex Rivera</div>' +
      '<div style="color: rgb(31, 32, 33)">Acme<span style="color: rgb(156, 92, 27)">.ai</span></div>' +
      '<div><a href="https://acme.example/" style="font-weight: 600; color: rgb(31, 32, 33); text-decoration: none">acme.example</a>' +
      '<span style="color: rgb(95, 87, 79)"> · </span>' +
      '<a href="mailto:alex@acme.example" style="color: rgb(95, 87, 79); text-decoration: none">alex@acme.example</a></div>' +
      '</td><!--EndFragment-->';
    const pasteEvent = new Event('paste', { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, 'clipboardData', {
      value: {
        getData: (type: string) => (type === 'text/html' ? orphanCells : ''),
        files: [],
      },
    });
    editor.view.dom.dispatchEvent(pasteEvent);
    const root = parse(editor.getHTML());

    // 3-column table layout survived intact instead of flattening into vertical paragraphs.
    const cells = root.querySelectorAll('table tr > td');
    expect(cells).toHaveLength(3);
    expect(cells[1].getAttribute('width')).toBe('2');
    expect(cells[1].getAttribute('bgcolor')).toBe('#f3a85c');

    // Existing styled links kept their https:// href, color, and text-decoration: none.
    const links = Array.from(root.querySelectorAll('a'));
    const siteLink = links.find((a) => a.textContent === 'acme.example');
    expect(siteLink?.getAttribute('href')).toBe('https://acme.example/');
    expect(siteLink?.getAttribute('style')).toContain('text-decoration: none');
    expect(siteLink?.getAttribute('style')).toContain('color: rgb(31, 32, 33)');

    const mailLink = links.find((a) => a.textContent === 'alex@acme.example');
    expect(mailLink?.getAttribute('href')).toBe('mailto:alex@acme.example');
    expect(mailLink?.getAttribute('style')).toContain('text-decoration: none');

    // Plain brand text "Acme.ai" was NOT turned into an unwanted hyperlink.
    expect(links.some((a) => a.textContent?.includes('Acme.ai'))).toBe(false);
    editor.destroy();
  });

  it('keeps plain-text URL/email auto-linking and links unlinked https:// URLs in HTML pastes (C1)', () => {
    const pasteWithData = (data: { text?: string; html?: string }) => {
      const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
      const ev = new Event('paste', { bubbles: true, cancelable: true }) as ClipboardEvent;
      Object.defineProperty(ev, 'clipboardData', {
        value: {
          getData: (type: string) => {
            if (type === 'text/html') return data.html ?? '';
            if (type === 'text/plain') return data.text ?? '';
            return '';
          },
          files: [],
        },
      });
      editor.view.dom.dispatchEvent(ev);
      const html = editor.getHTML();
      editor.destroy();
      return parse(html);
    };

    // Plain text: bare domain, explicit URL + email, mixed brand + explicit URL all link.
    const bare = pasteWithData({ text: 'example.com' });
    expect(bare.querySelectorAll('a')).toHaveLength(1);

    const urlAndEmail = pasteWithData({ text: 'https://example.com/a and ana@example.com' });
    expect(Array.from(urlAndEmail.querySelectorAll('a')).map((a) => a.getAttribute('href'))).toEqual([
      'https://example.com/a',
      'mailto:ana@example.com',
    ]);

    const mixed = pasteWithData({ text: 'See Acme.ai at https://example.com/a' });
    expect(mixed.querySelectorAll('a')).toHaveLength(2);

    // HTML paste: unlinked explicit https:// URL still links, while styled <a> keeps its style.
    const htmlWithRawUrl = pasteWithData({
      html: '<p><a href="https://example.com/styled" style="color: rgb(31, 32, 33); text-decoration: none">https://example.com/styled</a> and https://example.com/raw</p>',
    });
    const htmlLinks = Array.from(htmlWithRawUrl.querySelectorAll('a'));
    expect(htmlLinks.map((a) => a.getAttribute('href'))).toEqual([
      'https://example.com/styled',
      'https://example.com/raw',
    ]);
    expect(htmlLinks[0].getAttribute('style')).toContain('text-decoration: none');
  });

  it('preserves Windows CF_HTML orphan table cells wrapped in <html><body><!--StartFragment--> (C5)', () => {
    const editor = new Editor({ element: document.createElement('div'), extensions: composeEditorExtensions });
    const cfHtml = '<html><body><!--StartFragment--><td>A</td><td>B</td><!--EndFragment--></body></html>';
    const ev = new Event('paste', { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(ev, 'clipboardData', {
      value: {
        getData: (type: string) => (type === 'text/html' ? cfHtml : ''),
        files: [],
      },
    });
    editor.view.dom.dispatchEvent(ev);
    const cells = parse(editor.getHTML()).querySelectorAll('table tr > td');
    expect(cells).toHaveLength(2);
    expect(cells[0].textContent).toBe('A');
    expect(cells[1].textContent).toBe('B');
    editor.destroy();
  });

  it('sets data-signature-dark on live compose signatures using planEmailScheme without polluting serialized HTML (C4)', () => {
    const inspectDarkAttr = (signatureInnerHtml: string) => {
      const mount = document.createElement('div');
      const editor = new Editor({
        element: mount,
        extensions: composeEditorExtensions,
        content: `<p>Hi</p><div data-emailops-signature="">${signatureInnerHtml}</div>`,
      });
      const attr = mount.querySelector('[data-emailops-signature]')?.getAttribute('data-signature-dark') ?? null;
      const serialized = editor.getHTML();
      editor.destroy();
      return { attr, serialized };
    };

    const plain = inspectDarkAttr('<p>Ana Lopez</p>');
    expect(plain.attr).toBeNull();
    expect(plain.serialized).not.toContain('data-signature-dark');

    const lightDesigned = inspectDarkAttr('<p style="color: rgb(31, 32, 33)">Alex Rivera</p>');
    expect(lightDesigned.attr).toBe('invert');
    expect(lightDesigned.serialized).not.toContain('data-signature-dark');

    const alreadyDark = inspectDarkAttr(
      '<table><tbody><tr><td bgcolor="#111827" style="background-color: #111827; color: #ffffff"><p style="color: #ffffff">Alex</p></td></tr></tbody></table>',
    );
    expect(alreadyDark.attr).toBe('native');
    expect(alreadyDark.serialized).not.toContain('data-signature-dark');
  });

  it('normalizes HTML headlessly over an inert document without creating <img> on window.document', () => {
    const createElSpy = vi.spyOn(document, 'createElement');
    const out = normalizeComposeHtml(
      '<table><tbody><tr><td><a href="https://example.com"><img src="https://tracker.example/logo.png" width="40" height="20" alt="Logo"></a></td></tr></tbody></table>',
    );
    const createdImgsOnWindowDoc = createElSpy.mock.calls.filter(([tag]) => String(tag).toLowerCase() === 'img');
    createElSpy.mockRestore();
    expect(createdImgsOnWindowDoc).toHaveLength(0);
    expect(out).toContain('https://example.com');
    expect(out).toContain('https://tracker.example/logo.png');
    expect(out).toContain('width="40"');
  });
});
