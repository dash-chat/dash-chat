import { type Agent, setupAgents } from '../setup/setup-agents';

const EMAIL = 'welcome.test@example.org';

describe('Welcome screen', () => {
	let agent: Agent;

	before(async function () {
		[agent] = await setupAgents(this, [{ platform: 'any' }]);
	});

	it('shows the welcome screen on first launch', async () => {
		await agent.welcomePage.ready();
		expect(await agent.welcomePage.title.getText()).toBe(
			await agent.tr('welcomeTitle'),
		);
	});

	it('walks to Set Profile leaving no email, and focuses the name', async () => {
		await agent.welcomePage.continueButton.click();
		await agent.workInProgressPage.ready();
		expect(await agent.workInProgressPage.title.getText()).toBe(
			await agent.tr('workInProgressTitle'),
		);
		await agent.workInProgressPage.continueButton.click();
		await agent.stayConnectedPage.ready();
		expect(await agent.stayConnectedPage.title.getText()).toBe(
			await agent.tr('stayConnectedTitle'),
		);
		await agent.stayConnectedPage.continueButton.click();
		await agent.createProfilePage.ready();
		expect(await agent.createProfilePage.nameInputIsFocused()).toBe(true);
	});

	it('goes back through every step to the welcome screen', async () => {
		await agent.createProfilePage.back.click();
		await agent.stayConnectedPage.ready();
		await agent.stayConnectedPage.back.click();
		await agent.workInProgressPage.ready();
		await agent.workInProgressPage.back.click();
		await agent.welcomePage.ready();
	});

	it('blocks Continue on an invalid email', async () => {
		await agent.welcomePage.continueButton.click();
		await agent.workInProgressPage.ready();
		await agent.workInProgressPage.continueButton.click();
		await agent.stayConnectedPage.ready();
		expect(await agent.stayConnectedPage.continueButton.isEnabled()).toBe(true);
		await agent.stayConnectedPage.typeEmail('not-an-email');
		expect(await agent.stayConnectedPage.continueButton.isEnabled()).toBe(
			false,
		);
		expect(await agent.stayConnectedPage.emailInput.getText()).toContain(
			await agent.tr('contactEmailInvalid'),
		);
	});

	it('keeps a valid email across a visit to the terms', async () => {
		await agent.stayConnectedPage.typeEmail(EMAIL);
		expect(await agent.stayConnectedPage.continueButton.isEnabled()).toBe(true);
		await agent.stayConnectedPage.closeKeyboard();
		await agent.stayConnectedPage.termsLink.click();
		await agent.eulaPage.ready();
		expect(await agent.eulaPage.body.getText()).toContain(
			'End User Licence Agreement',
		);
		await agent.eulaPage.back.click();
		await agent.stayConnectedPage.ready();
		// The property: on a phone `getValue()` reads the attribute, which typing
		// does not change.
		expect(await agent.stayConnectedPage.emailField.getProperty('value')).toBe(
			EMAIL,
		);
	});

	it('creates a profile from Set Profile', async () => {
		await agent.stayConnectedPage.continueButton.click();
		await agent.createProfilePage.ready();
		await agent.createProfilePage.typeName('Welcome', 'Test');
		await agent.createProfilePage.closeKeyboard();
		await agent.createProfilePage.createButton.click();
		await agent.homePage.ready();
	});
});
