import { describe, expect, it } from 'vitest';
import { collapseQuotedThreadHtml } from './emailQuoteCollapse';

const LABEL = 'Show trimmed content';

function parse(html: string): Document {
  return new DOMParser().parseFromString(html, 'text/html');
}

describe('collapseQuotedThreadHtml', () => {
  it('returns plain emails without quoted threads unchanged', () => {
    const html = '<p>Hi team,</p><p>See you tomorrow at 10.</p>';
    const res = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(false);
    expect(res.html).toBe(html);
  });

  it('handles empty and whitespace-only input safely', () => {
    for (const input of ['', '   ', '<div><br></div>']) {
      const res = collapseQuotedThreadHtml(input, { inThread: true, toggleLabel: LABEL });
      expect(res.hasCollapsedQuotes).toBe(false);
      expect(res.html).toBe(input);
    }
  });

  it('collapses Gmail .gmail_quote containers behind a single toggle pill', () => {
    const html =
      '<div dir="ltr">Sounds good, let us do Thursday.</div>' +
      '<div class="gmail_quote gmail_quote_container">' +
      '<div dir="ltr" class="gmail_attr">On Mon, Jan 5, 2026 at 9:00 AM, Ana &lt;ana@example.com&gt; wrote:<br></div>' +
      '<blockquote class="gmail_quote">Can we move the call?' +
      '<div class="gmail_quote"><blockquote class="gmail_quote">Earlier note.</blockquote></div>' +
      '</blockquote></div>';

    const res = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);

    const doc = parse(res.html);
    const details = doc.querySelectorAll('details.eo-quoted-thread');
    expect(details).toHaveLength(1);
    expect(details[0].hasAttribute('open')).toBe(false);

    const summary = details[0].querySelector('summary.eo-quoted-toggle');
    expect(summary?.getAttribute('aria-label')).toBe(LABEL);
    expect(summary?.getAttribute('title')).toBe(LABEL);
    expect(doc.body.textContent).toContain('Sounds good, let us do Thursday.');
    expect(details[0].textContent).toContain('Can we move the call?');
    expect(details[0].textContent).toContain('Earlier note.');
  });

  it('collapses ProtonMail and Yahoo quote containers', () => {
    const proton =
      '<div>Thanks!</div>' +
      '<div class="protonmail_quote">On Tue, Jan 6, Bob wrote:<blockquote class="protonmail_quote">Original text</blockquote></div>';
    const protonRes = collapseQuotedThreadHtml(proton, { inThread: true, toggleLabel: LABEL });
    expect(protonRes.hasCollapsedQuotes).toBe(true);
    const protonDoc = parse(protonRes.html);
    expect(protonDoc.querySelectorAll('details.eo-quoted-thread')).toHaveLength(1);
    expect(protonDoc.querySelector('details.eo-quoted-thread')?.textContent).toContain('Original text');

    const yahoo = '<p>Got it.</p><div class="yahoo_quoted"><p>Previous email</p></div>';
    const yahooRes = collapseQuotedThreadHtml(yahoo, { inThread: true, toggleLabel: LABEL });
    expect(yahooRes.hasCollapsedQuotes).toBe(true);
    expect(parse(yahooRes.html).querySelector('details.eo-quoted-thread')?.textContent).toContain('Previous email');
  });

  it('collapses Apple Mail and Thunderbird blockquote[type="cite"] together with its attribution line', () => {
    const apple =
      '<div>Looks great to me.</div>' +
      '<div><br></div>' +
      '<div>On 6 Jan 2026, at 14:20, Sam &lt;sam@example.com&gt; wrote:</div>' +
      '<blockquote type="cite"><p>Please review the attached draft.</p></blockquote>';

    const res = collapseQuotedThreadHtml(apple, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details).not.toBeNull();
    expect(details?.textContent).toContain('On 6 Jan 2026');
    expect(details?.textContent).toContain('Please review the attached draft.');
    // Own reply remains outside <details>
    const ownClone = doc.body.cloneNode(true) as HTMLElement;
    ownClone.querySelector('details.eo-quoted-thread')?.remove();
    expect(ownClone.textContent).toContain('Looks great to me.');
    expect(ownClone.textContent).not.toContain('On 6 Jan 2026');
  });

  it('collapses Thunderbird .moz-cite-prefix and its following blockquote together', () => {
    const tb =
      '<p>Agreed.</p>' +
      '<div class="moz-cite-prefix">On 2026-01-06 10:00, Pat wrote:</div>' +
      '<blockquote type="cite"><p>Should we ship Friday?</p></blockquote>';
    const res = collapseQuotedThreadHtml(tb, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('Pat wrote:');
    expect(details?.textContent).toContain('Should we ship Friday?');
  });

  it('collapses Outlook #appendonsend and #divRplyFwdMsg together with all following sibling paragraphs', () => {
    const outlookWeb =
      '<div><p>I will take care of it today.</p></div>' +
      '<div id="appendonsend"></div>' +
      '<hr>' +
      '<div id="divRplyFwdMsg"><p><b>From:</b> Alex<br><b>Sent:</b> Monday<br><b>To:</b> Pat<br><b>Subject:</b> Re: Plan</p></div>' +
      '<div><p>Could you send the updated numbers?</p></div>';

    const res = collapseQuotedThreadHtml(outlookWeb, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('From:');
    expect(details?.textContent).toContain('Could you send the updated numbers?');
    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('I will take care of it today.');
  });

  it('collapses Outlook WordSection1 border-top header divider and all following quoted siblings (EN and ES)', () => {
    const outlookEs =
      '<div class="WordSection1">' +
      '<p class="MsoNormal">Perfecto, lo reviso mañana.</p>' +
      '<div><div style="border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0cm 0cm 0cm">' +
      '<p class="MsoNormal"><b>De:</b> Ana<br><b>Enviado el:</b> lunes, 5 de enero de 2026 10:00<br>' +
      '<b>Para:</b> Luis<br><b>Asunto:</b> Presupuesto</p>' +
      '</div></div>' +
      '<p class="MsoNormal">Hola Luis,</p>' +
      '<p class="MsoNormal">Te paso los detalles del proyecto.</p>' +
      '</div>';

    const res = collapseQuotedThreadHtml(outlookEs, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('Enviado el:');
    expect(details?.textContent).toContain('Te paso los detalles del proyecto.');

    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('Perfecto, lo reviso mañana.');
  });

  it('collapses quoted replies inside white-space:pre-wrap plain-text bodies while preserving links', () => {
    const plain =
      '<div style="white-space:pre-wrap;">See the doc at <a href="https://example.com/new">https://example.com/new</a>.\n\n' +
      'On Mon, 5 Jan 2026 at 10:00, Ana &lt;ana@example.com&gt;\nwrote:\n\n' +
      '&gt; Check <a href="https://example.com/old">https://example.com/old</a>\n' +
      '&gt; Let me know what you think.</div>';

    const res = collapseQuotedThreadHtml(plain, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details).not.toBeNull();
    expect(details?.querySelector('a')?.getAttribute('href')).toBe('https://example.com/old');
    expect(details?.textContent).toContain('Let me know what you think.');

    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.querySelector('a')?.getAttribute('href')).toBe('https://example.com/new');
    expect(own.textContent).not.toContain('Let me know what you think.');
  });

  it('collapses Spanish, French, German and Original Message markers in pre-wrap bodies', () => {
    const cases = [
      '<pre style="white-space:pre-wrap">Vale, hecho.\n\nEl lun, 5 ene 2026 a las 10:00, Ana escribió:\n&gt; ¿Puedes revisarlo?</pre>',
      '<div style="white-space:pre-wrap;">Merci !\n\nLe lun. 5 janv. 2026 à 10:00, Claire a écrit :\n&gt; Peux-tu vérifier ?</div>',
      '<div style="white-space:pre-wrap;">Passt.\n\nAm 05.01.2026 schrieb Max:\n&gt; Passt Donnerstag?</div>',
      '<pre style="white-space:pre-wrap">Done.\n\n-----Original Message-----\nFrom: Ana\nSent: Monday\nOriginal text.</pre>',
      '<pre style="white-space:pre-wrap">Sounds good.\n\nFrom: Ana &lt;ana@example.com&gt;\nSent: Monday, Jan 5\nTo: Bob\nSubject: Re: Call\n\nAre you free?</pre>',
      '<div style="white-space:pre-wrap;">Sure thing.\n\n&gt; Are you free tomorrow?\n&gt; Thanks!</div>',
    ];
    for (const html of cases) {
      const res = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
      expect(res.hasCollapsedQuotes, html).toBe(true);
      expect(parse(res.html).querySelectorAll('details.eo-quoted-thread')).toHaveLength(1);
    }
  });

  it('collapses a trailing bare blockquote inside a multi-message thread, but not in a single-message newsletter', () => {
    const trailingQuote =
      '<p>Agreed with your point below.</p><blockquote><p>We should postpone launch.</p></blockquote>';

    const inThreadRes = collapseQuotedThreadHtml(trailingQuote, { inThread: true, toggleLabel: LABEL });
    expect(inThreadRes.hasCollapsedQuotes).toBe(true);

    const singleRes = collapseQuotedThreadHtml(trailingQuote, { inThread: false, toggleLabel: LABEL });
    expect(singleRes.hasCollapsedQuotes).toBe(false);
    expect(singleRes.html).toBe(trailingQuote);
  });

  it('never collapses a mid-message pull quote blockquote even in a thread', () => {
    const article =
      '<p>Intro paragraph.</p>' +
      '<blockquote><p>A memorable pull quote from the article.</p></blockquote>' +
      '<p>Concluding paragraph with more commentary.</p>';

    const res = collapseQuotedThreadHtml(article, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(false);
    expect(res.html).toBe(article);
  });

  it('does not collapse forwarded messages (standalone or inside a thread), including Apple Mail forwards, while still collapsing replies that quote an earlier forward', () => {
    const forward =
      '<div>FYI, see the vendor reply below.</div>' +
      '<div class="gmail_quote">' +
      '<div class="gmail_attr">---------- Forwarded message ---------<br>From: Ana<br>Subject: Invoice</div>' +
      '<div>Invoice attached.</div></div>';

    expect(collapseQuotedThreadHtml(forward, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);
    expect(collapseQuotedThreadHtml(forward, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);

    const plainForward =
      '<div style="white-space:pre-wrap;">FYI\n\n---------- Forwarded message ---------\nFrom: Ana\nBody text.</div>';
    expect(collapseQuotedThreadHtml(plainForward, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
    expect(collapseQuotedThreadHtml(plainForward, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );

    // Apple Mail places "Begin forwarded message:" in a sibling <div> BEFORE <blockquote type="cite">.
    const appleForward =
      '<div>FYI, see below.</div>' +
      '<div>Begin forwarded message:</div>' +
      '<blockquote type="cite"><div><b>From:</b> Ana</div><div>Invoice attached.</div></blockquote>';
    expect(collapseQuotedThreadHtml(appleForward, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
    expect(collapseQuotedThreadHtml(appleForward, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );

    const threadReply =
      '<div>Thanks for forwarding!</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Tue, Jan 6, 2026, Bob wrote:</div>' +
      '<blockquote class="gmail_quote">FYI<br>---------- Forwarded message ---------<br>Invoice attached.</blockquote></div>';
    expect(collapseQuotedThreadHtml(threadReply, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(true);
  });

  it('does not collapse an Outlook forward in a thread whose Subject header has a FW/RV/WG/TR prefix', () => {
    const outlookFw =
      '<div><p>FYI, see vendor terms below.</p></div>' +
      '<div id="divRplyFwdMsg"><p><b>From:</b> Vendor<br><b>Sent:</b> Mon<br><b>To:</b> Pat<br>' +
      '<b>Subject:</b> FW: Terms</p></div>' +
      '<div><p>Attached are the updated terms.</p></div>';
    expect(collapseQuotedThreadHtml(outlookFw, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);

    const outlookRvEs =
      '<div class="WordSection1"><p>Te reenvío esto.</p>' +
      '<div><div style="border-top:solid #E1E1E1 1.0pt"><p><b>De:</b> Proveedor<br><b>Enviado el:</b> lunes<br>' +
      '<b>Asunto:</b> RV: Condiciones</p></div></div>' +
      '<p>Adjunto condiciones.</p></div>';
    expect(collapseQuotedThreadHtml(outlookRvEs, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
  });

  it('still collapses a trailing quote when a server disclaimer or Google Groups footer is appended after it', () => {
    const gmailWithDisclaimer =
      '<div dir="ltr">Approved, go ahead.</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Jan 5, 2026, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Can we proceed?</blockquote></div>' +
      '<p>CONFIDENTIALITY NOTICE: This email is intended only for the addressee.</p>';
    const res1 = collapseQuotedThreadHtml(gmailWithDisclaimer, { inThread: true, toggleLabel: LABEL });
    expect(res1.hasCollapsedQuotes).toBe(true);
    const doc1 = parse(res1.html);
    expect(doc1.querySelector('details.eo-quoted-thread')?.textContent).toContain('Can we proceed?');
    const own1 = doc1.body.cloneNode(true) as HTMLElement;
    own1.querySelector('details.eo-quoted-thread')?.remove();
    expect(own1.textContent).toContain('Approved, go ahead.');
    expect(own1.textContent).toContain('CONFIDENTIALITY NOTICE');

    const outlookWithDisclaimer =
      '<div class="WordSection1"><p>Sounds good.</p>' +
      '<div id="divRplyFwdMsg"><p><b>From:</b> Ana<br><b>Sent:</b> Mon<br><b>Subject:</b> Re: Plan</p></div>' +
      '<p>Original question.</p></div>' +
      '<p>This message is confidential.</p>';
    expect(
      collapseQuotedThreadHtml(outlookWithDisclaimer, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes,
    ).toBe(true);

    const groupsFooter =
      '<div dir="ltr">Count me in.</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Jan 5, 2026, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Who is joining?</blockquote></div>' +
      '<div>-- <br>You received this message because you are subscribed to the group.</div>';
    expect(collapseQuotedThreadHtml(groupsFooter, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      true,
    );
  });

  it('still collapses a normal reply when the sender prose mentions "forwarded message"', () => {
    const proseMention =
      '<div>Did you get the forwarded message I sent?</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Jan 5, 2026, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Checking in.</blockquote></div>';
    expect(collapseQuotedThreadHtml(proseMention, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      true,
    );
  });

  it('does not collapse interleaved HTML replies where the sender answers between quoted chunks', () => {
    const interleavedGmail =
      '<div>See inline:</div>' +
      '<div class="gmail_quote"><blockquote class="gmail_quote">Q1: What is the budget?</blockquote></div>' +
      '<div>A1: 5k.</div>' +
      '<div class="gmail_quote"><blockquote class="gmail_quote">Q2: When do we ship?</blockquote></div>' +
      '<div>A2: Friday.</div>';
    expect(collapseQuotedThreadHtml(interleavedGmail, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );

    const interleavedApple =
      '<div>Inline answers:</div>' +
      '<blockquote type="cite">Q1?</blockquote>' +
      '<div>Answer 1.</div>' +
      '<blockquote type="cite">Q2?</blockquote>';
    expect(collapseQuotedThreadHtml(interleavedApple, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
  });

  it('never counts hidden preheaders as own content before a quote', () => {
    const hiddenPreheaderOnly =
      '<div style="display:none;max-height:0;overflow:hidden">Hidden preview text</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Jan 5, 2026, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Hello</blockquote></div>';
    expect(
      collapseQuotedThreadHtml(hiddenPreheaderOnly, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes,
    ).toBe(false);
  });

  it('pulls a trailing inline attribution <span> out of a preceding paragraph into the collapsed block', () => {
    const html =
      '<p>Thanks!<br><span>On Mon, Jan 5, 2026, Ana wrote:</span></p>' +
      '<blockquote type="cite"><p>Earlier message.</p></blockquote>';
    const res = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('On Mon, Jan 5, 2026, Ana wrote:');
    expect(details?.textContent).toContain('Earlier message.');
    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('Thanks!');
  });

  it('never collapses the entire message when there is no own content before the quote', () => {
    const quoteOnly =
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Hello</blockquote></div>';
    const res = collapseQuotedThreadHtml(quoteOnly, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(false);
    expect(res.html).toBe(quoteOnly);
  });

  it('keeps <style> blocks intact outside the collapsed details element', () => {
    const html =
      '<style>.body { font-size: 15px; }</style>' +
      '<p class="body">Thanks!</p>' +
      '<div class="gmail_quote"><blockquote class="gmail_quote">Earlier</blockquote></div>';
    const res = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    expect(doc.querySelector('style')?.textContent).toContain('.body');
    expect(doc.querySelector('details.eo-quoted-thread style')).toBeNull();
  });

  it('never collapses a <pre> code snippet in an HTML email', () => {
    const codeEmail =
      '<p>Here is the CLI output:</p>' + '<pre><code>$ tool check\n&gt; step 1 ok\n&gt; step 2 ok</code></pre>';
    const res = collapseQuotedThreadHtml(codeEmail, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(false);
    expect(res.html).toBe(codeEmail);
  });

  it('keeps a standalone Outlook From/Sent forward visible when not in a thread, and collapses it in a thread', () => {
    const outlookFwd =
      '<div class="WordSection1">' +
      '<p class="MsoNormal">FYI see below.</p>' +
      '<div><div style="border:none;border-top:solid #E1E1E1 1.0pt">' +
      '<p class="MsoNormal"><b>From:</b> Ana<br><b>Sent:</b> Monday<br><b>To:</b> Bob<br><b>Subject:</b> Invoice</p>' +
      '</div></div>' +
      '<p class="MsoNormal">Please process this invoice.</p>' +
      '</div>';
    expect(collapseQuotedThreadHtml(outlookFwd, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
    expect(collapseQuotedThreadHtml(outlookFwd, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(true);
  });

  it('never inserts <details> directly inside table/tbody/tr/list containers (avoids HTML5 foster-parenting)', () => {
    const tableOutlook =
      '<table><tbody>' +
      '<tr><td><p>My reply inside a table cell.</p></td></tr>' +
      '<tr><td><div style="border-top:solid #E1E1E1 1.0pt"><p><b>From:</b> Ana<br><b>Sent:</b> Mon<br><b>To:</b> Bob</p></div></td></tr>' +
      '<tr><td><p>Previous row text.</p></td></tr>' +
      '</tbody></table>';
    const res = collapseQuotedThreadHtml(tableOutlook, { inThread: true, toggleLabel: LABEL });
    // Even if wrapped or left unwrapped, round-tripping through a real HTML parser
    // must NEVER foster-parent <details> above the table or break table structure.
    const doc = parse(res.html);
    expect(doc.querySelector('tbody > details, table > details, tr > details')).toBeNull();
    // Own reply must remain outside any <details>.
    const own = doc.body.cloneNode(true) as HTMLElement;
    for (const d of own.querySelectorAll('details.eo-quoted-thread')) d.remove();
    expect(own.textContent).toContain('My reply inside a table cell.');
  });

  it('never collapses the sender reply when an outer wrapper has border-top:none above an Outlook divider', () => {
    const wrapped =
      '<div style="border-top: none">' +
      '<p>My actual reply that must stay visible.</p>' +
      '<div style="border-top: solid #E1E1E1 1.0pt"><p><b>From:</b> Ana<br><b>Sent:</b> Monday<br><b>To:</b> Bob</p></div>' +
      '<p>Quoted previous message.</p>' +
      '</div>';
    const res = collapseQuotedThreadHtml(wrapped, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('My actual reply that must stay visible.');
    expect(doc.querySelector('details.eo-quoted-thread')?.textContent).toContain('Quoted previous message.');
  });

  it('does not collapse plain-text prose, inline replies, or single-message trailing chevrons', () => {
    const proseEs =
      '<div style="white-space:pre-wrap;">Hola,\n\nEl cliente nos escribió:\nNecesitamos el presupuesto antes del viernes.</div>';
    expect(collapseQuotedThreadHtml(proseEs, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);
    expect(collapseQuotedThreadHtml(proseEs, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);

    const proseEn = '<div style="white-space:pre-wrap;">Hi,\n\nOn Slack Sarah wrote:\nWe should launch Monday.</div>';
    expect(collapseQuotedThreadHtml(proseEn, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(false);

    const inlineReply =
      '<div style="white-space:pre-wrap;">Answers inline:\n\nOn Mon, 5 Jan 2026, Ana wrote:\n&gt; Question 1?\n\nMy answer 1.\n\n&gt; Question 2?\n\nMy answer 2.</div>';
    expect(collapseQuotedThreadHtml(inlineReply, { inThread: true, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );

    const singleChevron = '<div style="white-space:pre-wrap;">Build output:\n\n&gt; Ready in 200ms</div>';
    expect(collapseQuotedThreadHtml(singleChevron, { inThread: false, toggleLabel: LABEL }).hasCollapsedQuotes).toBe(
      false,
    );
  });

  it('absorbs empty leading <br> padding inside .gmail_extra so the toggle pill sits tight under the reply', () => {
    const gmailExtra =
      '<div dir="ltr">Sounds good!<br></div>' +
      '<div class="gmail_extra"><br><br>' +
      '<div class="gmail_quote">On Mon, Jan 5, 2026, Ana wrote:<blockquote class="gmail_quote">Earlier</blockquote></div>' +
      '<br></div>';

    const res = collapseQuotedThreadHtml(gmailExtra, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details).not.toBeNull();
    // No stray empty .gmail_extra wrapper with <br><br> left outside <details>.
    expect(doc.querySelector('.gmail_extra')?.closest('details.eo-quoted-thread')).toBe(details);
  });

  it('collapses Hotmail/Outlook.com #stopSpelling and .ecxgmail_quote replies in a thread', () => {
    const hotmail =
      '<div dir="ltr"><div>Thanks for the update!</div><br>' +
      '<div><div id="SkyDrivePlaceholder"></div><hr id="stopSpelling">' +
      'Date: Mon, 5 Jan 2026<br>Subject: Re: Plan<br>From: ana@example.com<br>To: bob@example.com<br><br>' +
      '<div dir="ltr">Previous Hotmail message.</div>' +
      '<div class="ecxgmail_extra"><div class="ecxgmail_quote">Older Gmail quote</div></div>' +
      '</div></div>';

    const res = collapseQuotedThreadHtml(hotmail, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('Previous Hotmail message.');
    expect(details?.textContent).toContain('Older Gmail quote');
    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('Thanks for the update!');
  });

  it('collapses HTC Mail #htc_header together with quoted siblings following its wrapper span', () => {
    const htc =
      '<span style="font-family: Arial">Looks good to me.<br><br>' +
      '<div id="htc_header">----- Original Message -----<br>De: Ana<br>Para: Bob<br>Asunto: Plan<br>Fecha: 5 Jan 2026</div>' +
      '</span><br>' +
      '<div dir="ltr">Previous message body.</div>';

    const res = collapseQuotedThreadHtml(htc, { inThread: true, toggleLabel: LABEL });
    expect(res.hasCollapsedQuotes).toBe(true);
    const doc = parse(res.html);
    const details = doc.querySelector('details.eo-quoted-thread');
    expect(details?.textContent).toContain('De: Ana');
    expect(details?.textContent).toContain('Previous message body.');
    const own = doc.body.cloneNode(true) as HTMLElement;
    own.querySelector('details.eo-quoted-thread')?.remove();
    expect(own.textContent?.trim()).toBe('Looks good to me.');
  });

  it('is idempotent when called on HTML that already has a collapsed quote', () => {
    const html = '<p>Reply</p><div class="gmail_quote"><blockquote>Old</blockquote></div>';
    const first = collapseQuotedThreadHtml(html, { inThread: true, toggleLabel: LABEL });
    const second = collapseQuotedThreadHtml(first.html, { inThread: true, toggleLabel: LABEL });
    expect(second.hasCollapsedQuotes).toBe(true);
    expect(parse(second.html).querySelectorAll('details.eo-quoted-thread')).toHaveLength(1);
  });
});
