//! Short-term keys for Claude at AWS, which Wye signs with the credentials of
//! the role that its machine has there.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gateway_core::{naming::escaped, token::hex};
use http::{
    Request, Uri,
    header::{AUTHORIZATION, CONTENT_TYPE},
    request,
};
use ring::{digest, hmac};
use serde::Deserialize;

use crate::{
    fetch::{self, Fetcher},
    proxy::Proxy,
    utc,
};

/// The metadata server of an EC2 instance. Only the instance reaches it.
const INSTANCE: &str = "http://169.254.169.254";

/// Where a task on ECS asks, with the path that a variable names.
const TASK: &str = "http://169.254.170.2";

/// What a role signs with, for a few hours.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Credentials {
    access_key_id: String,
    secret_access_key: String,
    token: String,
}

/// What the servers on this machine's side answer.
#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Credentials(Credentials),
    /// Why there are none, such as that EC2 may not take on the role.
    #[serde(rename_all = "PascalCase")]
    Refusal {
        message: String,
    },
}

/// A key for `service` in `region`, or why there is none.
pub(super) fn key(service: &str, region: &str) -> Result<String, String> {
    let var = |name: &str| std::env::var(name).ok();
    let sts = format!("https://sts.{region}.amazonaws.com/");
    let credentials = fetch::block_on(credentials(var, INSTANCE, &sts))?
        .map_err(|why| format!("not set, and no credentials came from AWS: {why}"))?;
    Ok(signed(&credentials, service, region, utc::now()))
}

/// The credentials of this machine's role. AWS says in variables where a pod
/// or a task gets its own, which its SDKs look for in this order too.
async fn credentials(
    var: impl Fn(&str) -> Option<String>,
    instance: &str,
    sts: &str,
) -> Result<Credentials, String> {
    let token_in = |file: &str| match std::fs::read_to_string(file) {
        Ok(token) => Ok(token.trim().to_owned()),
        Err(why) => Err(format!("{file}: {why}")),
    };
    if let (Some(file), Some(role)) = (var("AWS_WEB_IDENTITY_TOKEN_FILE"), var("AWS_ROLE_ARN")) {
        // A proxy can lead there, but not to the servers below, which answer
        // only this machine.
        let fetcher = Fetcher::new(&[], Proxy::from_env(var)?)?;
        return of_service_account(&fetcher, sts, &role, &token_in(&file)?).await;
    }
    let fetcher = Fetcher::new(&[], None)?;
    let of_task = var("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI").map(|path| format!("{TASK}{path}"));
    let Some(address) = of_task.or_else(|| var("AWS_CONTAINER_CREDENTIALS_FULL_URI")) else {
        return of_instance(&fetcher, instance).await;
    };
    let mut request = Request::get(address);
    if let Some(file) = var("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE") {
        request = request.header(AUTHORIZATION, token_in(&file)?);
    }
    read(&fetcher, request).await
}

/// Those of the role that a Kubernetes service account has (IRSA), for the
/// account's `token`. AWS's Security Token Service gives them out, at `sts`.
async fn of_service_account(
    fetcher: &Fetcher,
    sts: &str,
    role: &str,
    token: &str,
) -> Result<Credentials, String> {
    let form = format!(
        "Action=AssumeRoleWithWebIdentity&Version=2011-06-15&RoleSessionName=wye&RoleArn={}\
         &WebIdentityToken={}",
        escaped(role),
        escaped(token)
    );
    let request = Request::post(sts).header(CONTENT_TYPE, "application/x-www-form-urlencoded");
    let answer = fetcher.send(request, form.into()).await;
    let answer = answer.map_err(|why| format!("{sts}: {why}"))?;
    let xml = String::from_utf8_lossy(answer.body());
    let text_of = |element: &str| {
        let (_, rest) = xml.split_once(&format!("<{element}>"))?;
        Some(rest.split_once("</")?.0.to_owned())
    };
    let credentials = || {
        Some(Credentials {
            access_key_id: text_of("AccessKeyId")?,
            secret_access_key: text_of("SecretAccessKey")?,
            token: text_of("SessionToken")?,
        })
    };
    credentials().ok_or_else(|| {
        let status = answer.status().as_u16();
        // Never the token: AWS's API marks it as sensitive.
        let why = text_of("Message").unwrap_or_default();
        format!("{sts} answered {status}: {why}")
    })
}

/// Those of an EC2 instance, whose metadata server is at `server`.
async fn of_instance(fetcher: &Fetcher, server: &str) -> Result<Credentials, String> {
    let token = Request::put(format!("{server}/latest/api/token"))
        .header("x-aws-ec2-metadata-token-ttl-seconds", "60");
    let token = fetcher.read(token).await.map_err(|why| {
        format!(
            "{why}. Outside AWS, set provider_key to {{ env = \"NAME\" }} or {{ file = \"path\" }}"
        )
    })?;
    let get = |address: &str| Request::get(address).header("x-aws-ec2-metadata-token", &*token);
    let roles = format!("{server}/latest/meta-data/iam/security-credentials/");
    let role = fetcher.read(get(&roles)).await;
    let role = role.map_err(|why| format!("{why}. The instance may have no role"))?;
    let role = String::from_utf8_lossy(&role);
    let role = role.lines().next().unwrap_or_default();
    read(fetcher, get(&format!("{roles}{role}"))).await
}

/// The credentials that `request` gets.
async fn read(fetcher: &Fetcher, request: request::Builder) -> Result<Credentials, String> {
    let address = request.uri_ref().map(Uri::to_string).unwrap_or_default();
    match serde_json::from_slice(&fetcher.read(request).await?) {
        Ok(Answer::Credentials(credentials)) => Ok(credentials),
        Ok(Answer::Refusal { message }) => Err(format!("{address} answered: {message}")),
        // The parser's own error could repeat a part of a secret.
        Err(_) => Err(format!("{address} answered without credentials")),
    }
}

/// The key as AWS's own packages make it: the signed address of a call of
/// `CallWithBearerToken` at Unix time `now`, in Base64. It works for twelve
/// hours, or until the credentials end.
fn signed(credentials: &Credentials, service: &str, region: &str, now: u64) -> String {
    let time = utc::compact(now);
    let day = time.get(..8).unwrap_or_default();
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let host = format!("{service}.amazonaws.com");
    // In the order of the alphabet, which the signature wants.
    let query = format!(
        "Action=CallWithBearerToken&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={}\
         &X-Amz-Date={time}&X-Amz-Expires=43200&X-Amz-Security-Token={}&X-Amz-SignedHeaders=host",
        escaped(&format!("{}/{scope}", credentials.access_key_id)),
        escaped(&credentials.token),
    );
    let sha256 = |text: &str| hex(digest::digest(&digest::SHA256, text.as_bytes()).as_ref());
    let request = format!("POST\n/\n{query}\nhost:{host}\n\nhost\n{}", sha256(""));
    let text = format!("AWS4-HMAC-SHA256\n{time}\n{scope}\n{}", sha256(&request));
    let mut signature = format!("AWS4{}", credentials.secret_access_key).into_bytes();
    for part in [day, region, service, "aws4_request", &text] {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &signature);
        signature = hmac::sign(&key, part.as_bytes()).as_ref().to_vec();
    }
    let signature = hex(&signature);
    let address = format!("{host}/?{query}&X-Amz-Signature={signature}&Version=1");
    format!("{service}-api-key-{}", STANDARD.encode(address))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use wye_testkit::{TempDir, serve};

    use super::*;

    /// As the metadata servers write them, with AWS's example names.
    const CREDENTIALS: &str = r#"{
        "Code": "Success",
        "Type": "AWS-HMAC",
        "AccessKeyId": "ASIAIOSFODNN7EXAMPLE",
        "SecretAccessKey": "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "Token": "IQoJb3JpZ2luX2VjEXAMPLE//wEaCXVzLWVhc3QtMSJH+EXAMPLE==",
        "Expiration": "2027-01-01T13:09:05Z"
    }"#;

    /// As the Security Token Service writes them.
    const XML: &str = "<AssumeRoleWithWebIdentityResponse \
        xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\">\n  <AssumeRoleWithWebIdentityResult>\n    \
        <Credentials>\n      <AccessKeyId>ASIAIOSFODNN7EXAMPLE</AccessKeyId>\n      \
        <SecretAccessKey>wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY</SecretAccessKey>\n      \
        <SessionToken>IQoJb3JpZ2luX2VjEXAMPLE//wEaCXVzLWVhc3QtMSJH+EXAMPLE==</SessionToken>\n      \
        <Expiration>2027-01-01T13:09:05Z</Expiration>\n    </Credentials>\n  \
        </AssumeRoleWithWebIdentityResult>\n</AssumeRoleWithWebIdentityResponse>";

    /// A server that gives each of `answers` to one request, and the requests
    /// it got, in lowercase.
    fn answering(answers: &[(u16, &str)]) -> (String, Arc<Mutex<Vec<String>>>) {
        let mut answers: Vec<_> = answers.iter().map(|&(s, b)| (s, b.to_owned())).collect();
        answers.reverse();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let address = serve(move |request| {
            seen.lock().unwrap().push(request.to_lowercase());
            answers.pop().unwrap_or((500, "one too many".to_owned()))
        });
        (address, requests)
    }

    /// The name of the key that comes of these variables, or why none does.
    /// No test asks a server that it doesn't name.
    fn asked(vars: &[(&str, &str)], instance: &str, sts: &str) -> Result<String, String> {
        let var = |name: &str| {
            let (_, value) = vars.iter().find(|(n, _)| *n == name)?;
            Some((*value).to_owned())
        };
        let credentials = fetch::block_on(credentials(var, instance, sts)).unwrap();
        credentials.map(|credentials| {
            let Credentials {
                access_key_id,
                secret_access_key,
                token,
            } = credentials;
            assert_eq!(
                secret_access_key,
                "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
            );
            assert_eq!(
                token,
                "IQoJb3JpZ2luX2VjEXAMPLE//wEaCXVzLWVhc3QtMSJH+EXAMPLE=="
            );
            access_key_id
        })
    }

    const NOWHERE: &str = "http://127.0.0.1:9";

    /// What aws_bedrock_token_generator 1.1.0 and
    /// token_generator_for_aws_external_anthropic 1.0.0 sign for the same
    /// credentials at the same time. They put the token last, which changes
    /// nothing: the signature is over the sorted parameters.
    #[test]
    fn a_key_is_what_aws_s_own_packages_make() {
        let credentials: Credentials = serde_json::from_str(CREDENTIALS).unwrap();
        for (service, region, signature) in [
            (
                "bedrock",
                "us-west-2",
                "233da8d9ee18376926a118d0afffe0b1fcc06bb8e1c8f0830d287d9ac32d544f",
            ),
            (
                "bedrock",
                "eu-central-1",
                "a8a9fed794c0c7ee10a88334539550dc4f1b868bf88eb09b5c442f19c914f632",
            ),
            (
                "aws-external-anthropic",
                "us-west-2",
                "36815e0241e498de21a6bc6e68bb0484c631323d6cd07adee4f923bbda3b49bf",
            ),
        ] {
            // 2027-01-01 07:09:05 UTC
            let key = signed(&credentials, service, region, 1_798_787_345);
            let address = key.strip_prefix(&format!("{service}-api-key-")).unwrap();
            let address = String::from_utf8(STANDARD.decode(address).unwrap()).unwrap();
            assert_eq!(
                address,
                format!(
                    "{service}.amazonaws.com/?Action=CallWithBearerToken&X-Amz-Algorithm=\
                     AWS4-HMAC-SHA256&X-Amz-Credential=ASIAIOSFODNN7EXAMPLE%2F20270101%2F{region}\
                     %2F{service}%2Faws4_request&X-Amz-Date=20270101T070905Z&X-Amz-Expires=43200\
                     &X-Amz-Security-Token=IQoJb3JpZ2luX2VjEXAMPLE%2F%2FwEaCXVzLWVhc3QtMSJH%2B\
                     EXAMPLE%3D%3D&X-Amz-SignedHeaders=host&X-Amz-Signature={signature}&Version=1"
                )
            );
        }
    }

    #[test]
    fn an_instance_has_its_role_from_the_metadata_server() {
        let (server, requests) =
            answering(&[(200, "TOKEN"), (200, "my-role\n"), (200, CREDENTIALS)]);
        assert_eq!(
            asked(&[], &server, NOWHERE),
            Ok("ASIAIOSFODNN7EXAMPLE".to_owned())
        );
        let requests = requests.lock().unwrap();
        let roles = "/latest/meta-data/iam/security-credentials/";
        for (request, (line, header)) in requests.iter().zip([
            (
                "put /latest/api/token http/1.1\r\n",
                "\r\nx-aws-ec2-metadata-token-ttl-seconds: 60\r\n",
            ),
            (
                &*format!("get {roles} http/1.1\r\n"),
                "\r\nx-aws-ec2-metadata-token: token\r\n",
            ),
            (
                &*format!("get {roles}my-role http/1.1\r\n"),
                "\r\nx-aws-ec2-metadata-token: token\r\n",
            ),
        ]) {
            assert!(
                request.starts_with(line) && request.contains(header),
                "{request}"
            );
        }
        assert_eq!(requests.len(), 3);
    }

    /// Both of EKS's ways come before the role of the node that a pod is on.
    #[test]
    fn a_pod_has_a_role_of_its_own() {
        let dir = TempDir::new("aws-pod");
        let file = dir.join("token");
        std::fs::write(&file, "ey.POD\n").unwrap();
        let file = file.to_str().unwrap();

        let (server, requests) = answering(&[(200, CREDENTIALS)]);
        let address = format!("{server}/v1/credentials");
        let pod_identity = [
            ("AWS_CONTAINER_CREDENTIALS_FULL_URI", &*address),
            ("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE", file),
        ];
        assert!(asked(&pod_identity, NOWHERE, NOWHERE).is_ok());
        let request = &requests.lock().unwrap()[0];
        assert!(
            request.starts_with("get /v1/credentials http/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains("\r\nauthorization: ey.pod\r\n"),
            "{request}"
        );

        let (sts, requests) = answering(&[(200, XML)]);
        let irsa = [
            ("AWS_ROLE_ARN", "arn:aws:iam::123456789012:role/Wye"),
            ("AWS_WEB_IDENTITY_TOKEN_FILE", file),
            ("AWS_CONTAINER_CREDENTIALS_FULL_URI", NOWHERE),
        ];
        assert!(asked(&irsa, NOWHERE, &sts).is_ok());
        let request = &requests.lock().unwrap()[0];
        let form = "action=assumerolewithwebidentity&version=2011-06-15&rolesessionname=wye\
                    &rolearn=arn%3aaws%3aiam%3a%3a123456789012%3arole%2fwye&webidentitytoken=ey.pod";
        assert!(request.starts_with("post / http/1.1\r\n"), "{request}");
        assert!(request.ends_with(&format!("\r\n\r\n{form}")), "{request}");
        assert!(
            request.contains("\r\ncontent-type: application/x-www-form-urlencoded\r\n"),
            "{request}"
        );
    }

    #[test]
    fn an_error_says_where_it_ended_and_no_secret() {
        let roles = "/latest/meta-data/iam/security-credentials/";
        let refused = r#"{"Code":"AssumeRoleUnauthorizedAccess","Message":"EC2 cannot assume it"}"#;
        let typed_wrong = CREDENTIALS.replace("\"ASIAIOSFODNN7EXAMPLE\"", "[1]");
        for (answers, why) in [
            (
                &[(200, "TOKEN"), (404, "<?xml version=\"1.0\"?>")][..],
                format!("{roles} answered 404. The instance may have no role"),
            ),
            (
                &[(200, "TOKEN"), (200, "my-role"), (200, refused)],
                format!("{roles}my-role answered: EC2 cannot assume it"),
            ),
            (
                &[(200, "TOKEN"), (200, "my-role"), (200, &typed_wrong)],
                format!("{roles}my-role answered without credentials"),
            ),
        ] {
            let (server, _) = answering(answers);
            assert_eq!(asked(&[], &server, NOWHERE), Err(format!("{server}{why}")));
        }

        let why = asked(&[], NOWHERE, NOWHERE).unwrap_err();
        let start = format!("{NOWHERE}/latest/api/token: nothing listens there. Outside AWS, set");
        assert!(why.starts_with(&start), "{why}");

        let dir = TempDir::new("aws-errors");
        let file = dir.join("token");
        std::fs::write(&file, "ey.POD").unwrap();
        let without = XML.replace("SecretAccessKey", "Other");
        let denied = "<ErrorResponse><Error><Code>AccessDenied</Code><Message>Not authorized to \
                      perform sts:AssumeRoleWithWebIdentity</Message></Error></ErrorResponse>";
        for (status, xml, why) in [
            (
                403,
                denied,
                "403: Not authorized to perform sts:AssumeRoleWithWebIdentity",
            ),
            (200, &*without, "200: "),
        ] {
            let (sts, _) = answering(&[(status, xml)]);
            let irsa = |file| {
                [
                    ("AWS_ROLE_ARN", "arn:x"),
                    ("AWS_WEB_IDENTITY_TOKEN_FILE", file),
                ]
            };
            let error = asked(&irsa(file.to_str().unwrap()), NOWHERE, &sts);
            assert_eq!(error, Err(format!("{sts} answered {why}")));
            let gone = asked(&irsa("/gone"), NOWHERE, &sts).unwrap_err();
            assert!(gone.starts_with("/gone: "), "{gone}");
        }
    }
}
