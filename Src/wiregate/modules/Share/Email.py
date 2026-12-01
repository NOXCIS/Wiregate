import html
import re
import smtplib
import logging
from email import encoders
from email.header import Header
from email.mime.base import MIMEBase
from email.mime.multipart import MIMEMultipart
from email.mime.text import MIMEText
from email.utils import formataddr

# Set up logger
logger = logging.getLogger(__name__)

_EMAIL_TEMPLATE_PLACEHOLDER = re.compile(
    r'\{\{\s*(peer|configurationFile)\.([a-zA-Z0-9_]+)\s*\}\}'
)


def render_email_body_template(
    body: str,
    peer: dict,
    configuration_file: dict,
) -> str:
    """Replace allow-listed ``{{ peer.* }}`` / ``{{ configurationFile.* }}`` placeholders."""
    roots = {'peer': peer or {}, 'configurationFile': configuration_file or {}}

    def _replace(match: re.Match) -> str:
        root = roots.get(match.group(1), {})
        key = match.group(2)
        if not isinstance(root, dict) or key not in root:
            return ''
        value = root.get(key)
        if value is None:
            return ''
        return html.escape(str(value), quote=True)

    return _EMAIL_TEMPLATE_PLACEHOLDER.sub(_replace, body or '')





class EmailSender:
    def __init__(self, DashboardConfig):
        self.smtp = None
        self.DashboardConfig = DashboardConfig
        # Note: Attachments are created in-memory, no directory needed
        
    def Server(self):
        return self.DashboardConfig.GetConfig("Email", "server")[1]
    
    def Port(self):
        return self.DashboardConfig.GetConfig("Email", "port")[1]
    
    def Encryption(self):
        return self.DashboardConfig.GetConfig("Email", "encryption")[1]
    
    def Username(self):
        return self.DashboardConfig.GetConfig("Email", "username")[1]
    
    def Password(self):
        return self.DashboardConfig.GetConfig("Email", "email_password")[1]
    
    def SendFrom(self):
        return self.DashboardConfig.GetConfig("Email", "send_from")[1]

    def ready(self):
        logger.debug(f"Email server: {self.Server()}")
        return len(self.Server()) > 0 and len(self.Port()) > 0 and len(self.Encryption()) > 0 and len(self.Username()) > 0 and len(self.Password()) > 0

    def send(self, receiver, subject, body, includeAttachment=False, attachmentName="", attachmentData=None):
        if self.ready():
            try:
                self.smtp = smtplib.SMTP(self.Server(), port=int(self.Port()))
                self.smtp.ehlo()
                if self.Encryption() == "STARTTLS":
                    self.smtp.starttls()
                self.smtp.login(self.Username(), self.Password())
                
                # Create message using the updated create_message method
                message, error = self.create_message(
                    receiver,
                    subject,
                    body,
                    from_address=self.SendFrom(),
                    from_name=self.SendFrom(),
                    includeAttachment=includeAttachment,
                    attachmentName=attachmentName,
                    attachmentData=attachmentData
                )
                
                if error:
                    return False, error
                    
                self.smtp.sendmail(self.SendFrom(), receiver, message.as_string())
                self.smtp.close()
                return True, None
            except Exception as e:
                return False, f"Send failed | Reason: {e}"
        return False, "SMTP not configured"
    
    def create_message(self, receiver, subject, body, from_address, from_name, includeAttachment=False, attachmentName="", attachmentData=None):
        message = MIMEMultipart()
        message['Subject'] = subject
        message['From'] = formataddr((Header(from_name).encode(), from_address))
        message["To"] = receiver
        message.attach(MIMEText(body, "plain"))
        
        # If the attachment is requested and we have the data available in memory
        if includeAttachment and attachmentName and attachmentData is not None:
            # Create a MIME attachment from the in-memory data
            attachment = MIMEBase("application", "octet-stream")
            # If the configuration is text, encode it as UTF-8 bytes
            attachment.set_payload(attachmentData.encode("utf-8"))
            encoders.encode_base64(attachment)
            attachment.add_header("Content-Disposition", f"attachment; filename={attachmentName}")
            message.attach(attachment)
        
        return message, None


