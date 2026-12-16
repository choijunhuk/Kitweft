# Service readiness chains

Save each service command as a project profile with a required free TCP port. In the Service readiness chain panel, enter up to eight `name:port` pairs in the order to start them. Preview shows the exact saved commands and ports. **Start reviewed chain** is the only action that launches anything.

Before starting, Kitweft rechecks every saved profile, rejects duplicate or occupied ports, and refuses already supervised services. Each step starts through the packaged background supervisor. The next step waits for a fresh supervisor identity, an IPv4 or IPv6 loopback TCP listener, and evidence that its owner is the supervised process or a descendant. Each step uses a 15-second polling deadline. An inspection already in progress can extend that time. If a prerequisite fails, later steps do not start. Earlier successful services remain running and their run IDs are shown for explicit follow-up. The app does not stop them automatically or replay the chain on login.

A TCP connection alone does not establish ownership. If process or listener inspection is unavailable, readiness remains unconfirmed and the chain stops. Port availability is rechecked immediately before each launch, though another program can race a released reservation. Tests use an injected probe and start no real services. Native UI and real service acceptance remain separate.
