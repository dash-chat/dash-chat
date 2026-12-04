import { navigateToAddContact } from '../helpers/flows/exchange-contacts';
import { type Agent, setupAgents } from '../setup/setup-agents';

describe('QR scanner camera permission', () => {
	let agent: Agent;

	before(async function () {
		[agent] = await setupAgents(this, [{ platform: 'android' }]);
		await agent.stopApp();
		agent.revokeCameraPermission();
		await agent.startApp();
	});

	after(async () => {
		if (agent === undefined) return;
		agent.grantCameraPermission();
	});

	it('asks for camera access in place of the scanner when it has none', async () => {
		await agent.createProfilePage.createProfile('Nora');
		await navigateToAddContact(agent);
		await agent.addContactPage.scanTab.click();

		await expect(agent.addContactPage.allowCameraButton).toBeDisplayed();
		await expect(agent.addContactPage.selectImageButton).toBeDisplayed();
	});

	it('starts scanning once camera access is allowed', async () => {
		agent.grantCameraPermission();
		await agent.addContactPage.allowCameraButton.click();

		await expect(agent.addContactPage.allowCameraButton).not.toBeDisplayed();
	});
});
