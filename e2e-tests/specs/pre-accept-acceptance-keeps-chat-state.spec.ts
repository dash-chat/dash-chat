/**
 * Accepting a contact request must leave the requester's open chat exactly as
 * it was: an open actions menu, a draft and the scroll position all survive
 * the moment the chat settles on the space its acceptor created.
 */
import { backToHome } from '../helpers/flows/back-to-home';
import { createProfiles } from '../helpers/flows/create-profiles';
import {
	contactLinkOf,
	navigateToAddContact,
} from '../helpers/flows/exchange-contacts';
import { RENDER_SETTLE_WINDOW } from '../helpers/timeouts';
import { type Agent, setupAgents } from '../setup/setup-agents';

const MENU_MESSAGES = ['Request 1', 'Request 2', 'Request 3'];
const DRAFT_MESSAGE = 'Request with a draft';
const DRAFT = 'A draft Alice has not sent yet';
const SCROLLED_MESSAGES = Array.from(
	{ length: 30 },
	(_, i) => `Scrolled request ${i + 1}`,
);

describe('Pre-accept: accepting leaves the requester’s chat as it was', () => {
	let alice: Agent;
	let bob: Agent;
	let carol: Agent;
	let dave: Agent;

	/** Alice sends a contact request to `recipient`, and goes back home. */
	async function requestFromAlice(recipient: Agent): Promise<void> {
		const link = await contactLinkOf(recipient);
		await navigateToAddContact(alice);
		await alice.addContactPage.enterAddContactLink(link);
		await alice.directChatPage.ready();
		await backToHome([alice]);
	}

	/** `recipient` accepts Alice's request, and Alice's last message turns
	 *  delivered: the acceptance reached her and her messages were replayed
	 *  into the chat's space. */
	async function acceptAndWaitForReplay(
		recipient: Agent,
		lastMessage: string,
	): Promise<void> {
		await recipient.homePage.openChat('Alice');
		await recipient.directChatPage.acceptContactRequest();
		await alice.directChatPage.messages.waitForMessageStatus(lastMessage, [
			'delivered',
		]);
	}

	before(async function () {
		[alice, bob, carol, dave] = await setupAgents(this, [
			{ platform: 'any' },
			{ platform: 'any' },
			{ platform: 'any' },
			{ platform: 'any' },
		]);
		await createProfiles({ Alice: alice, Bob: bob, Carol: carol, Dave: dave });
		await requestFromAlice(bob);
		await requestFromAlice(carol);
		await requestFromAlice(dave);
	});

	// Each case ends with Alice in the chat it tested, and the next starts
	// from her chat list, whether or not the case passed.
	afterEach(async () => {
		// Escape closes desktop's hover menu; the mobile spotlight only closes
		// on a tap of its backdrop.
		await alice.keys('Escape');
		const backdrop = alice.directChatPage.messages.spotlightBackdrop;
		if (await backdrop.isDisplayed()) await backdrop.click();
		await backToHome([alice]);
	});

	it('keeps the actions menu Alice opened on a request message open and in place when Bob accepts', async () => {
		await alice.homePage.openChat('Bob');
		for (const text of MENU_MESSAGES) {
			await alice.directChatPage.composer.sendMessage(text);
		}
		const opened = await alice.directChatPage.messages.waitForMessage(
			MENU_MESSAGES[1],
		);
		await opened.openActions();
		// Measured once its opening animation, which scales it, is over.
		await opened.expectActionsMenuToStayOpen(RENDER_SETTLE_WINDOW);
		const before = {
			location: await opened.actionsMenu.getLocation(),
			size: await opened.actionsMenu.getSize(),
			text: await opened.actionsMenu.getText(),
		};

		await acceptAndWaitForReplay(bob, MENU_MESSAGES[2]);

		const current = await alice.directChatPage.messages.messageWithText(
			MENU_MESSAGES[1],
		);
		await current!.expectActionsMenuToStayOpen(RENDER_SETTLE_WINDOW);
		expect({
			location: await current!.actionsMenu.getLocation(),
			size: await current!.actionsMenu.getSize(),
			text: await current!.actionsMenu.getText(),
		}).toEqual(before);
	});

	it('keeps the draft Alice is writing when Carol accepts', async () => {
		await alice.homePage.openChat('Carol');
		await alice.directChatPage.composer.sendMessage(DRAFT_MESSAGE);
		await alice.directChatPage.composer.type(DRAFT);

		await acceptAndWaitForReplay(carol, DRAFT_MESSAGE);

		await alice.pause(RENDER_SETTLE_WINDOW);
		expect(await alice.directChatPage.composer.inputText()).toBe(DRAFT);
	});

	it('keeps Alice scrolled up where she was when Dave accepts', async () => {
		await alice.homePage.openChat('Dave');
		for (const text of SCROLLED_MESSAGES) {
			await alice.directChatPage.composer.sendMessage(text);
		}
		await alice.directChatPage.messages.waitForMessage(
			SCROLLED_MESSAGES[SCROLLED_MESSAGES.length - 1],
		);
		await alice.directChatPage.scroll.scrollUp();
		await alice.directChatPage.messages.scrollBottom.waitForDisplayed();
		const offset = await alice.directChatPage.scroll.scrollOffset();

		// TEMPORARY DEBUG: record what changes in the list while Dave accepts.
		await alice.execute(() => {
			const w = window as Window & { __dbg?: string[] };
			const log: string[] = [];
			w.__dbg = log;
			const list = document.querySelector(
				'[data-testid="direct-chat-messages"]',
			) as HTMLElement;
			let node = list.parentElement as HTMLElement;
			while (!/auto|scroll/.test(getComputedStyle(node).overflowY)) {
				node = node.parentElement as HTMLElement;
			}
			const inner = node.lastElementChild as HTMLElement;
			const trace = () =>
				(new Error().stack ?? '')
					.split('\n')
					.slice(2, 7)
					.map(l => l.trim().replace(/https?:\/\/[^/]+\//, ''))
					.join(' < ');
			const proto = Object.getOwnPropertyDescriptor(
				Element.prototype,
				'scrollTop',
			) as PropertyDescriptor;
			Object.defineProperty(node, 'scrollTop', {
				configurable: true,
				get() {
					return proto.get?.call(node);
				},
				set(v: number) {
					log.push(
						`SET scrollTop ${proto.get?.call(node)} -> ${v} :: ${trace()}`,
					);
					proto.set?.call(node, v);
				},
			});
			for (const name of ['scrollTo', 'scrollBy', 'scrollIntoView'] as const) {
				const original = Element.prototype[name] as (
					this: Element,
					...args: unknown[]
				) => void;
				Element.prototype[name] = function (this: Element, ...args: unknown[]) {
					log.push(
						`CALL ${name} on ${describe(this)} ${JSON.stringify(args)} :: ${trace()}`,
					);
					original.apply(this, args);
				} as never;
			}
			const describe = (n: Node): string => {
				if (!(n instanceof Element))
					return `#text(${n.textContent?.slice(0, 20)})`;
				const h = n.getAttribute('data-message-hash');
				return `${n.tagName}[${n.getAttribute('data-testid') ?? ''}|${h ? h.slice(0, 6) : ''}|${String(n.getAttribute('class') ?? '').slice(0, 40)}|${(n.textContent ?? '').replace(/\s+/g, ' ').slice(0, 30)}|h=${Math.round(n.getBoundingClientRect().height)}]`;
			};
			const state = () => {
				const r = node.getBoundingClientRect();
				const c = document.elementFromPoint(
					r.left + r.width / 2,
					r.top + r.height / 2,
				);
				return `t=${Math.round(performance.now())} st=${node.scrollTop} ih=${inner.getBoundingClientRect().height.toFixed(1)} nh=${r.height} center=${c ? describe(c) : 'none'} centerTop=${c ? Math.round(c.getBoundingClientRect().top) : ''}`;
			};
			log.push(
				`INIT ${state()} innerIsScrollInner=${inner.className}|node=${node.className}`,
			);
			new MutationObserver(records => {
				if (log.length > 600) return;
				const parts = records.slice(0, 4).map(
					rec =>
						`${rec.type}@${describe(rec.target)} +[${Array.from(rec.addedNodes).map(describe).join(',')}] -[${Array.from(
							rec.removedNodes,
						)
							.map(n =>
								n instanceof Element
									? `${n.tagName}|${(n.textContent ?? '').slice(0, 30)}`
									: '#text',
							)
							.join(',')}]`,
				);
				log.push(
					`MO n=${records.length} t=${Math.round(performance.now())} ${layout()} :: ${parts.join(' ;; ').slice(0, 300)}`,
				);
			}).observe(inner, { childList: true, subtree: true });
			const rowTop = (n: number) => {
				const row = Array.from(
					list.querySelectorAll('[data-message-hash]'),
				).find(el => el.textContent?.includes(`Scrolled request ${n} `));
				return row ? Math.round(row.getBoundingClientRect().top) : 'none';
			};
			const layout = () =>
				`st=${node.scrollTop} ih=${inner.getBoundingClientRect().height.toFixed(1)} top3=${rowTop(3)} top10=${rowTop(10)} top20=${rowTop(20)} top28=${rowTop(28)} tall=${Array.from(
					list.querySelectorAll('[data-message-hash]'),
				)
					.filter(el => Math.round(el.getBoundingClientRect().height) !== 35)
					.map(
						el =>
							`${(el.textContent ?? '').replace(/[^0-9]/g, '')}:${Math.round(el.getBoundingClientRect().height)}`,
					)
					.join(',')}`;
			let lastLayout = layout();
			log.push(`FRAME0 ${lastLayout}`);
			const sample = () => {
				const now = layout();
				if (now !== lastLayout && log.length <= 600) {
					lastLayout = now;
					log.push(`FRAME t=${Math.round(performance.now())} ${now}`);
				}
				requestAnimationFrame(sample);
			};
			requestAnimationFrame(sample);
			new ResizeObserver(() => {
				if (log.length <= 600)
					log.push(`RO t=${Math.round(performance.now())} ${layout()}`);
			}).observe(inner);
			node.addEventListener('scroll', () => {
				if (log.length <= 600) log.push(`SCROLL ${state()}`);
			});
		});

		await acceptAndWaitForReplay(
			dave,
			SCROLLED_MESSAGES[SCROLLED_MESSAGES.length - 1],
		);

		await alice.pause(RENDER_SETTLE_WINDOW);
		const debugLog = await alice.execute(
			() => (window as Window & { __dbg?: string[] }).__dbg ?? [],
		);
		for (const line of debugLog) console.log(`SCROLLDBG ${line}`);
		expect(await alice.directChatPage.scroll.scrollOffset()).toBe(offset);
		expect(await alice.directChatPage.messages.scrollBottom.isDisplayed()).toBe(
			true,
		);
	});
});
