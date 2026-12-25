import AuthenticationServices
import Foundation

/// A passkey's answer to one card, as `approvals/finish` takes it.
struct Assertion: Encodable, Equatable, Sendable {
    let id: String
    let clientDataJSON: String
    let authenticatorData: String
    let signature: String
}

/// Asks for the person's passkey over the challenge the server made for one card.
@MainActor
final class PasskeyPrompt: NSObject, ASAuthorizationControllerDelegate,
    ASAuthorizationControllerPresentationContextProviding
{
    private var controller: ASAuthorizationController?
    private var continuation: CheckedContinuation<ASAuthorization, Error>?

    func assertion(for begin: Contract.ApprovalBegin) async throws -> Assertion {
        guard let challenge = Base64URL.decode(begin.challenge), !challenge.isEmpty else {
            throw Failure.unexpected("no challenge")
        }
        let allowed = begin.allow.compactMap(Base64URL.decode)
        guard allowed.count == begin.allow.count else {
            throw Failure.unexpected("a passkey id is not base64url")
        }
        let request = ASAuthorizationPlatformPublicKeyCredentialProvider(
            relyingPartyIdentifier: begin.rpId
        ).createCredentialAssertionRequest(challenge: challenge)
        request.allowedCredentials = allowed.map {
            ASAuthorizationPlatformPublicKeyCredentialDescriptor(credentialID: $0)
        }
        request.userVerificationPreference = .required

        let controller = ASAuthorizationController(authorizationRequests: [request])
        controller.delegate = self
        controller.presentationContextProvider = self
        self.controller = controller
        defer { self.controller = nil }
        let authorization: ASAuthorization = try await withCheckedThrowingContinuation {
            continuation = $0
            controller.performRequests()
        }
        guard
            let answer = authorization.credential
                as? ASAuthorizationPlatformPublicKeyCredentialAssertion
        else { throw Failure.unexpected("the answer was not a passkey's") }
        return Assertion(
            id: Base64URL.encode(answer.credentialID),
            clientDataJSON: Base64URL.encode(answer.rawClientDataJSON),
            authenticatorData: Base64URL.encode(answer.rawAuthenticatorData),
            signature: Base64URL.encode(answer.signature))
    }

    private func finish(_ result: Result<ASAuthorization, Error>) {
        continuation?.resume(with: result)
        continuation = nil
    }

    nonisolated func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithAuthorization authorization: ASAuthorization
    ) {
        MainActor.assumeIsolated { finish(.success(authorization)) }
    }

    nonisolated func authorizationController(
        controller: ASAuthorizationController, didCompleteWithError error: Error
    ) {
        let failure: Failure =
            (error as? ASAuthorizationError)?.code == .canceled
            ? .cancelled : .problems([error.localizedDescription])
        MainActor.assumeIsolated { finish(.failure(failure)) }
    }

    nonisolated func presentationAnchor(for controller: ASAuthorizationController)
        -> ASPresentationAnchor
    {
        MainActor.assumeIsolated { AppWindow.current() }
    }
}
